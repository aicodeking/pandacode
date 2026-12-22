import type { VoiceConfiguration, VoiceProfileInput, VoiceEvent, VoiceFailure, VoiceLocalCatalog, VoiceLocalModel, VoiceMicDevice, VoicePreferences } from './voice-types';
import { VOICE_CANCELLED } from './voice-types';
import { encodeRenderSegment, type RenderOp } from './render-segment';
import type { LoomMemoryGovernorStats, LoomTelemetry } from './bridge';
import realVoiceCatalog from '../src-tauri/src/voice/local/catalog.json';
import { previewHub, previewRepos } from './preview-github-hub';
import { createPreviewFileExplorer } from './preview-file-explorer';
import { invokeLocalModels, previewLocalProviderModels } from './preview-local-models';
import type { AgentEvent, BrowserStatus, FileEntry, GitStatus, JournalWatermark, LinkedPull, Message, MessagePage, Project, ProjectFolder, Provider, ProviderId, ProviderModel, RepoStatusInfo, Session, TaskStage, ToolActivity } from './types';
import { TASK_DESCRIPTION_PREVIEW_LENGTH } from './types';
import { fallbackModel } from './model-catalog';
import { historicalProvider } from './provider-handoff';
import { isPreviewableFile } from './file-links';
import { DISMISS_BATCH } from './thread-errors';
import { normalizeProjectDisplayName, projectTitle } from './project-title';
import type { CommandPanel, GoalState } from './command-center';
import { createPreviewArchitect, DESIGN_DOC_CONFLICT, formatDesignDocStamp, parseDesignDocStamp } from './preview-architect';
import { namedTeamSetup } from './team-mode';
import type { TeamSnapshot, TeamWorker } from './architect-types';
import { createPreviewCloud, createPreviewVm } from './preview-vm';
import { createPreviewTurnChanges } from './preview-turn-changes';
// Bundled with the preview, not lazily imported: a late module load during a paused test clock stalled startup.
import { invokeBots, previewBotBusy } from './preview-bots';
import { invokeRemote, previewRemoteStart } from './preview-remote';
import { installPreviewComputer, invokeComputer } from './preview-computer';
import { installPandaOsHooks, invokePandaOs, isPreviewInstallChat, requirePreviewInstallHarness } from './preview-pandaos';
import { PANDAOS_INSTALL_MODE_LOCKED, PANDAOS_INSTALL_TEAM_LOCKED } from './pandaos-core';
import { assertDesignWritable, createPreviewDesign } from './preview-design';
import { previewProgress } from './preview-progress';
import { BRIEF_ID, GALLERY_ID, briefAnswer, briefMessages, briefTimings, briefTools, galleryMessages } from './preview-traces';
import { createPreviewSkills } from './preview-skills';
import { createPreviewSkillManager } from './preview-skill-manager';
import { previewCapabilities } from './preview-capabilities';
import { recipesCommand } from './preview-recipes';
import { hasChosenProjectIcon, invokeProjectIcons } from './preview-project-icons';
import { openCodePreviewKey, openCodePreviewModels, previewOpenCodeChoices, previewOpenCodeSelection } from './preview-opencode';
const turnChanges = createPreviewTurnChanges();
const now = Date.now();
const previewScenario = new URLSearchParams(typeof location === 'undefined' ? '' : location.search);
const ghScenario = previewScenario.get('gh');
let previewGhInstalled = ghScenario !== 'missing' && ghScenario !== 'install-failed';
const ghInstallInfo = () => ({ installed: previewGhInstalled, version: previewGhInstalled ? '2.62.0' : null, install: 'brew install gh', path: previewGhInstalled ? '/opt/homebrew/bin/gh' : null });
let previewUvxInstalled = previewScenario.get('uv') !== 'missing';
let previewColabCliInstalled = false;
const sampleReadme = '<div align="center">\n\n<img src="docs/banner.png" alt="Orbit banner" width="100%" onerror="alert(1)"/>\n\n[![Build](https://img.shields.io/badge/build-passing-green)](https://example.com/ci)\n\n<script>alert(1)</script>\n\n<a href="https://example.com/x" download class="toast">Get</a>\n\n</div>\n\n# Orbit\n\nA tiny search index for the browser preview.\n\n## Usage\n\n- Build the index with `createSearchIndex`.\n- Call `search(query)`.\n\n> Results are case-insensitive.\n';
const sampleSource = '// Browser preview — sample source\nexport function createSearchIndex(items) {\n  return {\n    search(query) {\n      return items.filter(item =>\n        item.title.toLowerCase().includes(query.toLowerCase())\n      );\n    }\n  };\n}\n';
const previewWorkspaceFiles = ['index.html', '.gitignore', 'README.md', 'package.json', 'tsconfig.json', 'src/main.ts', 'src/style.css', 'src/components/search.ts', 'src/components/search.test.ts', 'src/lib/search-index.ts', 'public/favicon.svg', 'docs/design notes.md'];
const sampleTestOutput = 'PASS src/components/search.test.ts\n  ✓ filters results as the query changes\n  ✓ preserves keyboard selection\n\nTests: 12 passed, 12 total\nTime: 0.8s\nSample output — no command was executed.';
function encodeTool(tool: ToolActivity): string { return JSON.stringify({ type: 'tool_activity', version: 1, ...tool }); }
let projects: Project[] = [{ id: 'project-1', name: 'orbit', path: '/Users/you/Projects/orbit' }, { id: 'project-2', name: 'pandacode', path: '/Users/you/Projects/pandacode' }];
const previewExplorer = createPreviewFileExplorer();
let sessions: Session[] = [
  { id: 'session-1', projectId: 'project-1', title: 'Make search feel instant', provider: 'claude', model: 'sonnet', mode: 'ask', status: 'idle', createdAt: now - 420000, updatedAt: now, archived: false, worktreePath: null, resumeId: 'preview-session', lastResponseAt: now - 300000 },
  { id: 'session-2', projectId: 'project-1', title: 'Refine the navigation', provider: 'codex', model: '', mode: 'ask', status: 'idle', createdAt: now - 8200000, updatedAt: now - 8000000, archived: false, worktreePath: null, resumeId: null, lastResponseAt: null },
  { id: 'session-3', projectId: 'project-1', title: 'Add keyboard shortcuts', provider: 'kimi', model: '', mode: 'ask', status: 'idle', createdAt: now - 86400000, updatedAt: now - 86400000, archived: false, worktreePath: null, resumeId: null, lastResponseAt: null },
  { id: 'session-4', projectId: 'project-2', title: 'Explore the project', provider: 'codex', model: '', mode: 'ask', status: 'idle', createdAt: now - 345600000, updatedAt: now - 172800000, archived: false, worktreePath: null, resumeId: null, lastResponseAt: now - 259200000 },
];
if (typeof location !== 'undefined' && new URLSearchParams(location.search).has('trace')) sessions = [...sessions, { id: 'session-5', projectId: 'project-1', title: 'Polish the trace view', provider: 'claude', model: 'sonnet', mode: 'ask', status: 'idle', createdAt: now - 60000, updatedAt: now + 1000, archived: false, worktreePath: null, resumeId: null, lastResponseAt: now }];
if (typeof location !== 'undefined' && new URLSearchParams(location.search).has('trace')) sessions = [...sessions,
  { id: BRIEF_ID, projectId: 'project-1', title: 'Morning brief', provider: 'claude', model: 'sonnet', mode: 'ask', status: 'idle', createdAt: now - 50000, updatedAt: now + 2000, archived: false, worktreePath: null, resumeId: null, lastResponseAt: null },
  { id: GALLERY_ID, projectId: 'project-1', title: 'Tool gallery', provider: 'claude', model: 'sonnet', mode: 'ask', status: 'idle', createdAt: now - 40000, updatedAt: now + 3000, archived: false, worktreePath: null, resumeId: null, lastResponseAt: now - 100000 }];
// Turn cards (src/turn-card.ts): opt in with ?cards for a thread with a short reply and a long one with changes.
const slowTurn = typeof location !== 'undefined' && new URLSearchParams(location.search).has('slowturn');
/** ?shortreply: the command finishes, then a one-line reply too short to fill the space its folded trace gave up. */
const shortReply = typeof location !== 'undefined' && new URLSearchParams(location.search).has('shortreply');
const showCards = typeof location !== 'undefined' && new URLSearchParams(location.search).has('cards');
if (showCards) sessions = [{ id: 'session-cards', projectId: 'project-1', title: 'Turn cards', provider: 'claude', model: 'sonnet', mode: 'ask', status: 'idle', createdAt: now - 30000, updatedAt: now + 4000, archived: false, worktreePath: null, resumeId: null, lastResponseAt: now - 1000 }, ...sessions];
// The preview persists sidebar preferences only, never sample conversation data.
const THREAD_ORDER_KEY = 'pandacode.preview.threadOrder';
type ThreadOrder = { id: string; pinned: boolean; sidebarOrder: number | null };
function loadThreadOrder(): void {
  let saved: unknown;
  try { saved = JSON.parse(localStorage.getItem(THREAD_ORDER_KEY) ?? '[]'); } catch { return; }
  if (!Array.isArray(saved)) return;
  for (const entry of saved) {
    if (!entry || typeof entry.id !== 'string' || typeof entry.pinned !== 'boolean'
      || entry.sidebarOrder !== null && (!Number.isSafeInteger(entry.sidebarOrder) || entry.sidebarOrder < 0)) continue;
    const task = sessions.find(task => task.id === entry.id);
    if (task) { task.pinned = entry.pinned; task.sidebarOrder = entry.sidebarOrder; }
  }
}
function saveThreadOrder(order: ThreadOrder[]): void {
  // Write before applying, so storage failures do not leave an unsaved UI order.
  localStorage.setItem(THREAD_ORDER_KEY, JSON.stringify(order));
  const saved = new Map(order.map(entry => [entry.id, entry]));
  for (const task of sessions) {
    const entry = saved.get(task.id);
    if (entry) { task.pinned = entry.pinned; task.sidebarOrder = entry.sidebarOrder; }
  }
}
function threadOrder(task: Session): ThreadOrder { return { id: task.id, pinned: Boolean(task.pinned), sidebarOrder: task.sidebarOrder ?? null }; }
function compareThreadOrder(a: Session, b: Session): number {
  const activity = (task: Session) => task.lastPromptAt == null ? task.lastResponseAt ?? task.createdAt : Math.max(task.lastPromptAt, task.lastResponseAt ?? 0);
  return Number(Boolean(b.pinned)) - Number(Boolean(a.pinned))
    || (a.sidebarOrder ?? Number.MAX_SAFE_INTEGER) - (b.sidebarOrder ?? Number.MAX_SAFE_INTEGER)
    || activity(b) - activity(a) || a.id.localeCompare(b.id);
}
for (const s of sessions) {
  s.pinned = false;
  s.sidebarOrder = null;
  s.taskStage = s.lastResponseAt ? 'review' : 'pending';
  s.taskDescription = '';
  s.completedAt = null;
}
// One sample task already tracks a GitHub issue so chips have something to show.
sessions[2].issue = { kind: 'issue', number: 131, url: 'https://github.com/orbit-labs/orbit/issues/131', title: 'Keyboard shortcut cheat sheet', state: 'open', checkedAt: now };
// Sidebar sections showcase: opt in with ?sections so default session counts stay unchanged.
if (typeof location !== 'undefined' && new URLSearchParams(location.search).has('sections')) {
  const sample = (id: string, projectId: string, title: string, extra: Partial<Session>): Session => ({ id, projectId, title, provider: 'claude', model: 'sonnet', mode: 'ask', status: 'idle', createdAt: now - 7200000, updatedAt: now - 60000, archived: false, worktreePath: null, resumeId: null, lastResponseAt: null, pinned: false, sidebarOrder: null, taskStage: 'review', taskDescription: '', completedAt: null, ...extra });
  sessions.push(
    sample('sections-running', 'project-1', 'Speed up the search index', { status: 'running', taskStage: 'in_progress', lastPromptAt: now - 95000 }),
    sample('sections-approval', 'project-2', 'Migrate settings storage', { provider: 'codex', model: '', status: 'waiting_approval', taskStage: 'in_progress', lastPromptAt: now - 240000 }),
    sample('sections-review-1', 'project-1', 'Fix the flaky filter test', { lastPromptAt: now - 1500000, lastResponseAt: now - 1200000 }),
    sample('sections-review-2', 'project-2', 'Write the release notes', { provider: 'codex', model: '', lastPromptAt: now - 11000000, lastResponseAt: now - 10800000 }),
    sample('sections-done-1', 'project-1', 'Add dark mode tokens', { taskStage: 'completed', lastResponseAt: now - 90000000, completedAt: now - 86000000 }),
    sample('sections-done-2', 'project-2', 'Remove the old onboarding', { taskStage: 'completed', lastResponseAt: now - 200000000, completedAt: now - 190000000 }),
    sample('sections-done-3', 'project-1', 'Document the keyboard map', { provider: 'kimi', model: '', taskStage: 'completed', lastResponseAt: now - 300000000, completedAt: now - 290000000 }),
    // Needs you without running: a failed run you have not seen, and a usage limit.
    sample('sections-failed', 'project-2', 'Upgrade the build toolchain', { status: 'error', lastPromptAt: now - 900000, lastResponseAt: now - 600000 }),
    sample('sections-limited', 'project-1', 'Profile startup time', { lastPromptAt: now - 1800000, lastResponseAt: now - 1700000, limitedAt: now - 1700000, limitedUntil: now + 3600000 }),
    sample('sections-pinned', 'project-1', 'Release checklist for 1.0', { pinned: true, sidebarOrder: 0, lastResponseAt: now - 432000000 }),
    // A long title on a worktree branch with a linked pull request.
    sample('sections-long', 'project-2', 'Redesign the sidebar rows so long titles, branches and pull requests all fit on one line', { taskStage: 'pending', worktreePath: '/Users/you/Projects/pandacode-worktrees/sidebar', worktreeBranch: 'pandacode/sidebar-redesign-compact-rows', pullRequest: { kind: 'pull', number: 482, url: 'https://github.com/aicodeking/pandacode/pull/482', title: 'Compact sidebar rows', state: 'open', checkedAt: now }, lastPromptAt: now - 172000000, lastResponseAt: now - 170000000 }),
    sample('sections-chat', 'sections-chat-project', 'Explain the borrow checker', { taskStage: 'pending', lastPromptAt: now - 7000000, lastResponseAt: now - 6900000 }),
    ...['Compare two date libraries', 'Draft a short changelog', 'Name the new CLI flag'].map((title, index) => sample(`sections-chat-${index + 2}`, 'sections-chat-project', title, { taskStage: 'pending', lastPromptAt: now - 9000000 - index * 3600000, lastResponseAt: now - 8900000 - index * 3600000 })),
    // Enough threads for "Show more" in a folder and paging in Completed.
    ...['Tidy the logger', 'Rename the config keys', 'Split the router', 'Cache the icon lookups', 'Drop the legacy flag', 'Add a retry to uploads', 'Trim the bundle'].map((title, index) => sample(`sections-many-${index}`, 'project-1', title, { taskStage: 'pending', lastResponseAt: now - 200000000 - index * 9000000 })),
    ...['Pin the Node version', 'Fix the tooltip offset', 'Translate the menus', 'Audit the CSP', 'Retire the old icons', 'Speed up cold start', 'Archive old logs', 'Bump the parser', 'Clean the fixtures'].map((title, index) => sample(`sections-old-${index}`, index % 2 ? 'project-2' : 'project-1', title, { taskStage: 'completed', lastResponseAt: now - 310000000 - index * 30000000, completedAt: now - 300000000 - index * 30000000 })),
  );
  // Finished keeps every finished task until it is settled; the folder and chat samples are not
  // finished (pending), so the folders and Chats still have rows to show.
  for (const s of sessions) if (/^session-\d$/.test(s.id)) s.taskStage = 'pending';
  projects.push({ id: 'sections-chat-project', name: 'Chat', path: '/Users/you/PandaCode Chats/chat-5ec7105a' });
  // These finished while another thread was open, so they show unread (failed ones wait in Active).
  localStorage.setItem('pandacode.sidebar.unreviewed', JSON.stringify(['sections-review-1', 'sections-review-2', 'sections-failed']));
}
// Damaged saved rows showcase: opt in with ?unreadable so default session counts stay unchanged. Like native's
// display decoder (storage/display.rs), a listing row names the fields it could not read in `unreadableFields`
// and keeps a placeholder: an unreadable title reads "Unavailable", an unreadable worktree path as null and an
// unreadable project path as "Unavailable". The task's saved subagent row is seeded beside `mirrorSubagents`.
if (typeof location !== 'undefined' && new URLSearchParams(location.search).has('unreadable')) {
  const damaged: Session & { unreadableFields: string[] } = { id: 'unreadable-task', projectId: 'unreadable-project', title: 'Unavailable', provider: 'codex', model: '', mode: 'ask', status: 'idle', createdAt: now - 3600000, updatedAt: now - 2300000, archived: false, worktreePath: null, resumeId: null, lastResponseAt: now - 2300000, lastPromptAt: now - 2400000, pinned: false, sidebarOrder: null, taskStage: 'review', taskDescription: '', completedAt: null, unreadableFields: ['title', 'worktreePath'] };
  sessions.push(damaged);
  projects.push({ id: 'unreadable-project', name: 'Orbit (damaged rows)', path: 'Unavailable', addedOrder: projects.length + 1, unreadableFields: ['path'] } as Project);
}
// Saved pins and ranks apply to every sample, the ?sections ones included.
loadThreadOrder();
let id = 10;
const ROUTING_KEY = 'pandacode.preview.routing';
let previewRouting = { enabled: true, mode: 'balanced', minP: 0.5, profiler: 'missing', error: null as string | null };
try { previewRouting = { ...previewRouting, ...JSON.parse(localStorage.getItem(ROUTING_KEY) ?? '{}') }; } catch { /* Defaults. */ }
let previewExclusions = { providers: [] as string[], models: [] as { provider: string; model: string }[] };
// Two seeded tiers; keys are the mock's normalized model names.
let previewTiers: Record<string, string> = { 'claude-sonnet-5-5': 'S', 'deepseek-v4-pro': 'B' };
/** Stand-in for native grouping: one row per model name across harnesses; experimental or default entries are unrated. */
function previewTierModels(pool: { provider: string; model: string; name: string }[]) {
  const rows = new Map<string, { key: string; name: string; cardId: string | null; providers: string[]; rated: boolean }>();
  for (const m of pool) {
    const key = m.name.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
    const rated = !/exp|default|adaptive/i.test(m.name);
    const row = rows.get(key) ?? { key, name: m.name, cardId: rated ? key : null, providers: [], rated };
    if (!row.providers.includes(m.provider)) row.providers.push(m.provider);
    rows.set(key, row);
  }
  return [...rows.values()];
}
let previewHealth = [{ provider: 'commandcode', model: 'gpt-6.1-sol', reason: 'Two runs in a row ended with a provider error (sample).', until: Date.now() + 8 * 60_000, failures: 2, providerDown: false }];
const saveRouting = () => { try { localStorage.setItem(ROUTING_KEY, JSON.stringify(previewRouting)); } catch { /* Kept in memory only. */ } };
/** Deterministic stand-in for Panda Router: longer text reads as harder, later pool entries as pricier and stronger. */
function previewRoute(text: string, pool: { provider: string; model: string; name: string }[]) {
  const difficulty = Math.min(0.95, 0.2 + text.length / 400);
  const rated = pool.map((m, i) => ({ provider: m.provider, model: m.model, name: m.name, cardId: `${m.provider}:${m.model}`, pSuccess: Math.max(0.05, Math.min(0.99, 0.95 - difficulty * 0.6 + (i % 7) * 0.05)), estCostUsd: 0.002 * (1 + (i % 9)), estLatencyMs: 2000 + i * 100 }));
  const score = (m: typeof rated[number]) => previewRouting.mode === 'quality' ? m.pSuccess : previewRouting.mode === 'cheapest' ? (m.pSuccess >= previewRouting.minP ? 1 - m.estCostUsd : -1) : m.pSuccess - m.estCostUsd * 5;
  const ranking = [...rated].sort((a, b) => score(b) - score(a));
  return { pick: ranking[0] ?? null, ranking, unrated: [], difficulty: Math.max(1, Math.round(difficulty * 10)), category: /test|bug|fix/i.test(text) ? 'debugging' : 'general coding', profiler: 'onnx', latencyMs: 12 };
}
let previewClaudeMode: 'inherit' | 'subscription' = 'inherit';
let previewClaudeRefresh = true;
let previewClaudeCodeMode = false;
let previewTelemetryOff = false;
/** A sample of `providers/privacy.rs` COVERAGE, one row per status. */
const previewPrivacy = () => ({ off: previewTelemetryOff, harnesses: [
  { provider: 'claude', name: 'Claude Code', status: 'off', detail: 'Usage telemetry, error reports and surveys. Remote feature flags and remotely started sessions stop.' },
  { provider: 'codex', name: 'Codex', status: 'off', detail: 'Analytics and feedback uploads.' },
  { provider: 'cline', name: 'Cline', status: 'manual', detail: 'No per-launch switch. Opt out in Cline’s settings.' },
  { provider: 'antigravity', name: 'Antigravity', status: 'partial', detail: 'Task sessions through the agy CLI only; agy may save the choice with your Google account. Its console, usage checks and standalone ACP server have no verified switch.' },
  { provider: 'github-copilot', name: 'GitHub Copilot CLI', status: 'unknown', detail: 'No verified switch.' },
] });
// Provider environment in the preview lives in memory so the Settings UI can be tested in a browser.
// A plain variable carries its value; a secret one holds it here but only ever reports `secret: true`.
interface PreviewEnvEntry { name: string; secret: boolean; value?: string }
const previewEnvState = { global: [] as PreviewEnvEntry[], providers: {} as Record<string, PreviewEnvEntry[]>, useGlobal: {} as Record<string, boolean> };
/** The wire shape: a plain variable carries its value, a secret one has no `value` key at all. */
const previewEnvEntries = (vars: PreviewEnvEntry[]) => vars.map(entry => entry.secret ? { name: entry.name, secret: true } : { name: entry.name, secret: false, value: entry.value ?? '' });
function previewProviderConfiguration(): Record<string, unknown> {
  return {
    executablePaths: {}, claudeConnectionMode: previewClaudeMode, claudeCliRefresh: previewClaudeRefresh, claudeCodeMode: previewClaudeCodeMode,
    globalEnvironment: previewEnvEntries(previewEnvState.global),
    environment: Object.fromEntries(Object.entries(previewEnvState.providers).map(([provider, vars]) => [provider, previewEnvEntries(vars)])),
    useGlobalEnvironment: previewEnvState.useGlobal,
    providers: providers.map(provider => [provider.id, provider.name]),
    glmKeySaved: false, glmKeyFromEnvironment: false, deepseekKeySaved: false, deepseekKeyFromEnvironment: false, commandcodeKeySaved: false, commandcodeKeyFromEnvironment: false, mimoKeySaved: false, mimoKeyFromEnvironment: false, alibabaKeySaved: false, alibabaKeyFromEnvironment: false, mimoEndpoint: previewMimoEndpoint, mimoEndpoints: previewMimoEndpoints, secureStorageAvailable: false,
  };
}
const traceRoot = '/Users/you/Projects/orbit';
const traceIndex = `${traceRoot}/src/lib/search-index.ts`;
const traceJson = (value: unknown) => JSON.stringify(value, null, 2);
const traceTools: Omit<ToolActivity, 'id'>[] = [
  { name: 'Bash', status: 'completed', input: traceJson({ command: 'rg -n createSearchIndex src', description: 'Find index usage' }), output: 'src/components/search.ts:3:import { createSearchIndex } from "../lib/search-index";\nsrc/components/search.ts:11:const index = createSearchIndex(items);\nsrc/lib/search-index.ts:5:export function createSearchIndex(items: Item[]) {\nSample output — no command was executed.' },
  { name: 'Read', status: 'completed', input: traceJson({ file_path: traceIndex }), output: 'import type { Item } from "./types";\n\nexport interface SearchIndex {\n  search(query: string): Item[];\n}\n\nexport function createSearchIndex(items: Item[]): SearchIndex {\n  return {\n    search(query) {\n      return items.filter(item =>\n        item.title.toLowerCase().includes(query.toLowerCase())\n      );\n    }\n  };\n}' },
  { name: 'Grep', status: 'completed', input: traceJson({ pattern: 'toLowerCase', path: 'src' }), output: 'src/components/search.ts\nsrc/lib/search-index.ts\nsrc/lib/sort.ts\nsrc/components/filter.ts' },
  { name: 'Glob', status: 'completed', input: traceJson({ pattern: 'src/**/*.test.ts' }), output: 'src/components/search.test.ts\nsrc/lib/search-index.test.ts' },
  { name: 'Edit', status: 'completed', input: traceJson({ file_path: traceIndex, old_string: '    search(query) {\n      return items.filter(item =>\n        item.title.toLowerCase().includes(query.toLowerCase())', new_string: '    search(query) {\n      const needle = normalize(query);\n      return items.filter(item =>\n        normalize(item.title).includes(needle)' }), output: `The file ${traceIndex} has been updated successfully.` },
  { name: 'Write', status: 'completed', input: traceJson({ file_path: `${traceRoot}/src/lib/normalize.ts`, content: '// Case- and accent-insensitive comparison key.\nexport function normalize(text: string): string {\n  return text\n    .normalize("NFKD")\n    .replace(/\\p{M}/gu, "")\n    .toLowerCase();\n}\n' }), output: `File created successfully at: ${traceRoot}/src/lib/normalize.ts` },
  { name: 'WebSearch', status: 'completed', input: traceJson({ query: 'unicode case folding javascript' }), output: 'Web search results for query: "unicode case folding javascript"\n\nLinks: ' + JSON.stringify([{ title: 'String.prototype.toLowerCase() - JavaScript | MDN', url: 'https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/String/toLowerCase' }, { title: 'Unicode Case Folding', url: 'https://www.unicode.org/Public/UCD/latest/ucd/CaseFolding.txt' }, { title: 'Case folding in JavaScript — Stack Overflow', url: 'https://stackoverflow.com/questions/1695233/case-folding-javascript' }, { title: 'String.prototype.normalize() - MDN', url: 'https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/String/normalize' }]) },
  { name: 'WebFetch', status: 'completed', input: traceJson({ url: 'https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/String/localeCompare', prompt: 'Does localeCompare support case-insensitive comparison?' }), output: 'Yes. Pass `{ sensitivity: "base" }` (or "accent") as the options argument and localeCompare ignores case differences.' },
  { name: 'TodoWrite', status: 'completed', input: traceJson({ todos: [{ content: 'Normalize queries and titles', status: 'completed', activeForm: 'Normalizing queries and titles' }, { content: 'Run the test suite', status: 'in_progress', activeForm: 'Running the test suite' }, { content: 'Update the README usage notes', status: 'pending', activeForm: 'Updating the README' }] }), output: 'Todos have been modified successfully.' },
  { name: 'Command', status: 'completed', input: `/bin/zsh -lc "npm test"\nWorking directory: ${traceRoot}`, output: `Exit code: 0\n${sampleTestOutput}` },
  { name: 'Bash', status: 'failed', input: traceJson({ command: 'npm run lint -- src/lib', description: 'Lint the library folder' }), output: 'src/lib/normalize.ts\n  3:10  error  Unicode property escapes need the "u" flag  regexp/require-unicode-regexp\n\n1 error found\nnpm ERR! Lifecycle script `lint` failed with exit code 1\nExit code: 1\nSample output — no command was executed.' },
  { name: 'mcp__github__list_pull_requests', status: 'completed', input: traceJson({ owner: 'orbit-labs', repo: 'orbit', state: 'open' }), output: traceJson([{ number: 142, title: 'Faster search index', state: 'open' }, { number: 139, title: 'Keyboard cheat sheet', state: 'open' }]) },
];
const traceMessages: Message[] = [
  { id: 101, sessionId: 'session-5', role: 'user', content: 'Make search ignore case and accents, then check the tests.', createdAt: now - 604800000 },
  { id: 102, sessionId: 'session-5', role: 'assistant', content: 'I’ll find where the index is used, normalize both sides of the comparison, and run the tests.', createdAt: now - 604790000 },
  ...traceTools.map((tool, i): Message => ({ id: 110 + i, sessionId: 'session-5', role: 'tool', content: encodeTool({ id: `trace-tool-${i}`, ...tool }), createdAt: now - 604780000 + i * 1000 })),
  { id: 130, sessionId: 'session-5', role: 'assistant', content: 'Search now compares a normalized form of the query and each title, so case and accents no longer matter.\n\n- Added `normalize()` in `src/lib/normalize.ts`.\n- The tests pass; lint flags the new regex and needs the `u` flag follow-up.', createdAt: now - 604000000 },
];
// Trace showcase thread: opt in with ?trace so default session counts stay unchanged.
const cardTool = (id: string, name: string, input: string, output: string) => encodeTool({ id, name, status: 'completed', input, output });
const cardMessages: Message[] = [
  { id: 9001, sessionId: 'session-cards', role: 'user', content: 'Which file owns the search index?', createdAt: now - 30000, turnDurationMs: 4000 },
  { id: 9002, sessionId: 'session-cards', role: 'assistant', content: 'The index lives in `src/search-index.ts`; `createSearchIndex()` builds it once per data set.', createdAt: now - 26000 },
  { id: 9003, sessionId: 'session-cards', role: 'user', content: 'Make the results update instantly and keep keyboard navigation working.', createdAt: now - 20000, turnDurationMs: 5_410_000 },
  { id: 9004, sessionId: 'session-cards', role: 'tool', content: cardTool('card-read', 'Read', 'src/components/search.ts', sampleSource), createdAt: now - 19000 },
  { id: 9005, sessionId: 'session-cards', role: 'tool', content: cardTool('card-shot', 'Read', 'design/search-results.png', 'Image read'), createdAt: now - 18000 },
  { id: 9006, sessionId: 'session-cards', role: 'tool', content: cardTool('card-test', 'Bash', 'npm test -- search', sampleTestOutput), createdAt: now - 15000 },
  { id: 9007, sessionId: 'session-cards', role: 'assistant', content: 'Search now responds as you type.\n\n- **The index is built once.** `createSearchIndex()` moved out of the input handler, so a keystroke only queries it.\n- **Rendering is limited to the visible rows.** `renderResults()` draws the first 50 matches and the list virtualizes the rest.\n- **Keyboard navigation is unchanged.** ↑/↓ still move the selection and Enter opens the result; the existing tests cover both.\n\nI also added a test that types ten characters in a row and checks the index is built only once. Every search test passes.\n\nOne follow-up worth considering: the index is rebuilt when the data set changes, which happens on every sync. If syncs get frequent, an incremental update would avoid the rebuild entirely.', createdAt: now - 1000 },
];
const showTrace = typeof location !== 'undefined' && new URLSearchParams(location.search).has('trace');
const previewJournals = new Map<string, JournalWatermark>();
const previewRecovered = new Set<string>(['session-1', 'session-4']);
function previewJournalWatermark(sessionId: string, beforeId?: unknown): JournalWatermark | undefined {
  if (beforeId != null) return undefined;
  const task = sessions.find(item => item.id === sessionId);
  if (!task) return undefined;
  const live = task.status === 'running' || task.status === 'waiting' || task.status === 'waiting_approval' || timers.has(sessionId);
  if (!live && !previewRecovered.has(sessionId)) return undefined;
  const list = messages[sessionId] ?? [];
  let transcript = 0, tools = 0;
  for (const message of list) {
    if (message.id > transcript) transcript = message.id;
    if (message.role === 'tool') tools++;
  }
  const prior = previewJournals.get(sessionId);
  const advanced = !prior || transcript > prior.transcript || tools > prior.tools;
  const mark: JournalWatermark = {
    sequence: advanced ? (prior?.sequence ?? 0) + 1 : prior!.sequence,
    transcript, tools, terminal: prior?.terminal ?? 0, approvals: prior?.approvals ?? 0,
  };
  previewJournals.set(sessionId, mark);
  return mark;
}
const messages: Record<string, Message[]> = { ...(showCards ? { 'session-cards': cardMessages } : {}), ...(showTrace ? { 'session-5': traceMessages, [BRIEF_ID]: briefMessages, [GALLERY_ID]: galleryMessages } : {}), 'session-1': [
  { id: 1, sessionId: 'session-1', role: 'user', content: 'Search feels a little slow. Can you make it respond instantly as I type, and keep the keyboard navigation working?', createdAt: now - 420000 },
  { id: 2, sessionId: 'session-1', role: 'assistant', content: 'I’ll trace how the search input updates the results, then check the keyboard interactions.', createdAt: now - 410000 },
  { id: 3, sessionId: 'session-1', role: 'tool', content: encodeTool({ id: 'sample-read', name: 'Read', status: 'completed', input: 'src/components/search.ts', output: sampleSource }), createdAt: now - 400000 },
  { id: 4, sessionId: 'session-1', role: 'assistant', content: 'The input was rebuilding the search index on every keystroke. I moved the index outside the input handler and limited rendering to the visible results.\n\n### What changed\n\n- **One index per dataset.** Reused across queries, refreshed when the data changes.\n- **Immediate feedback.** Results update locally as you type.\n- **Keyboard navigation preserved.** ↑ and ↓ move through results; Enter opens the selection.\n\n```ts\nconst index = createSearchIndex(items);\n\ninput.addEventListener("input", () => {\n  renderResults(index.search(input.value));\n});\n```\n\nThe changes are ready to review in the panel on the right.', createdAt: now - 300000 },
  { id: 5, sessionId: 'session-1', role: 'tool', content: encodeTool({ id: 'sample-bash', name: 'Bash', status: 'completed', input: 'npm test -- --runInBand', output: sampleTestOutput }), createdAt: now - 290000 },
  { id: 7, sessionId: 'session-1', role: 'tool', content: 'Legacy tool report\nOlder saved output remains readable.', createdAt: now - 280000 },
  { id: 8, sessionId: 'session-1', role: 'tool', content: 'Tool finished', createdAt: now - 270000 },
], 'session-4': [{ id: 6, sessionId: 'session-4', role: 'assistant', content: 'The project is a small native workspace for coding agents.', createdAt: now - 259200000 }] };
const providers: Provider[] = [
  { id: 'claude', name: 'Claude Code', installed: true, path: '/sample/bin/claude', version: 'Sample provider', models: ['sonnet', 'opus', 'haiku'].map(id => fallbackModel('claude', id)) },
  { id: 'codex', name: 'Codex', installed: true, path: '/sample/bin/codex', version: 'Sample provider', models: [] },
  { id: 'kimi', name: 'Kimi Code', installed: true, path: '/sample/bin/kimi', version: 'Sample provider', models: [] },
  { id: 'opencode', name: 'OpenCode', installed: true, path: '/sample/bin/opencode', version: 'Sample provider', models: [] },
  { id: 'glm', name: 'GLM Coding Plan', installed: true, path: '/sample/bin/claude', version: 'Sample provider', models: [] },
  { id: 'local', name: 'Local Models', installed: true, path: null, version: 'Built in', models: [] },
  { id: 'antigravity', name: 'Antigravity', installed: false, path: null, version: '', models: [] },
  { id: 'grok', name: 'Grok Build', installed: true, path: '/sample/bin/grok', version: 'grok 1.0.40 (sample)', models: [] },
  { id: 'mimo', name: 'MiMo Token Plan', installed: true, path: '/sample/bin/claude', version: 'Sample provider', models: [] },
  { id: 'alibaba', name: 'Alibaba Token Plan', installed: true, path: '/sample/bin/claude', version: 'Sample provider', models: [] },
  { id: 'pi', name: 'Pi', installed: true, path: '/sample/bin/pi', version: 'Sample provider', models: [] },
  { id: 'deepseek', name: 'DeepSeek', installed: true, path: '/sample/bin/dsh', version: 'Sample provider', models: [] },
  { id: 'commandcode', name: 'Command Code', installed: true, path: '/sample/bin/command-code', version: '1.87.1 (sample)', models: [] },
  { id: 'cline', name: 'Cline', installed: true, path: '/sample/bin/cline', version: '3.0.73 (sample)', models: [] },
  { id: 'kilo', name: 'Kilo Code', installed: true, path: '/sample/bin/kilo', version: '7.3.41 (sample)', models: [] },
  { id: 'goose', name: 'Goose', installed: true, path: '/sample/bin/goose', version: '1.38.0 (sample)', models: [] },
  { id: 'qwen', name: 'Qwen Code', installed: true, path: '/sample/bin/qwen', version: '0.29.0 (sample)', models: [] },
  { id: 'letta', name: 'Letta Code', installed: true, path: '/sample/bin/letta-acp', version: '0.1.11 (sample)', models: [] },
  { id: 'fx', name: 'fx', installed: true, path: '/sample/bin/fx', version: '0.0.18 (sample)', models: [] },
  { id: 'omp', name: 'Oh My Pi', installed: false, path: null, version: '', models: [] },
  { id: 'github-copilot', name: 'GitHub Copilot CLI', installed: true, path: '/sample/bin/copilot', version: 'GitHub Copilot CLI 1.0.82 (sample)', models: [] },
  { id: 'muse', name: 'Muse Code', installed: true, path: '/sample/bin/muse', version: 'Muse Code 1.4.7 (sample)', models: [] },
  { id: 'devin', name: 'Devin CLI', installed: true, path: '/sample/bin/devin', version: 'devin 3000.11.216 (sample)', models: [] },
  { id: 'zcode', name: 'ZCode', installed: true, path: '/sample/bin/zcode', version: '3.16.3', models: [] },
  { id: 'hermes', name: 'Hermes Agent', installed: true, path: '/sample/bin/hermes', version: 'hermes 0.5.0 (sample)', models: [] },
  { id: 'cursor', name: 'Cursor CLI', installed: true, path: '/sample/bin/cursor-agent', version: '2026.10.22-27dcf5f (sample)', models: [] },
  { id: 'vibe', name: 'Mistral Vibe', installed: true, path: '/sample/bin/vibe-acp', version: 'Sample provider', models: [] },
];
/* Mirrors the native list_providers contract: install state at once, each version the cached one or '' until probed;
 * the probe reports by `provider-versions` ({ versions, done }) shortly after (force clears the cache). Tests: `window.__previewHoldVersions
 * = true` (before load) keeps each report until `window.__previewReleaseVersions()`. */
const PREVIEW_VERSION_PROBE_MS = 400;
let previewVersionsProbed = false;
let previewVersionProbe: number | undefined;
function listPreviewProviders(force: boolean): Provider[] {
  if (force) previewVersionsProbed = false;
  const listed = providers.map(p => ({ ...p, version: previewVersionsProbed ? p.version : '' }));
  if (!previewVersionsProbed && previewVersionProbe === undefined) {
    const report = () => {
      previewVersionProbe = undefined; previewVersionsProbed = true;
      // Like the native probe round: every installed harness reported (a failed probe as ''), then done.
      emit('provider-versions', { versions: Object.fromEntries(providers.filter(p => p.installed).map(p => [p.id, p.version])), done: true });
    };
    const w = window as typeof window & { __previewHoldVersions?: boolean; __previewReleaseVersions?: () => void };
    if (w.__previewHoldVersions) { previewVersionProbe = -1; w.__previewReleaseVersions = report; }
    else previewVersionProbe = window.setTimeout(report, PREVIEW_VERSION_PROBE_MS);
  }
  return listed;
}
// Mirrors providers::mimo::ENDPOINTS; the native side is the authority.
const previewMimoEndpoints = [
  { id: 'token-plan-cn', url: 'https://token-plan-cn.xiaomimimo.com/anthropic', label: 'Token Plan · China cluster' },
  { id: 'token-plan-sgp', url: 'https://token-plan-sgp.xiaomimimo.com/anthropic', label: 'Token Plan · Singapore cluster' },
  { id: 'token-plan-ams', url: 'https://token-plan-ams.xiaomimimo.com/anthropic', label: 'Token Plan · Europe cluster' },
  { id: 'api', url: 'https://api.xiaomimimo.com/anthropic', label: 'Pay-as-you-go API' },
];
let previewMimoEndpoint: string | null = null;
const AGENTS_DOCK_KEY = 'pandacode.preview.agents-dock';
let previewAgentsDockPreferences = { enabled: false, keepOnScreen: true, pinned: false };
try { previewAgentsDockPreferences = { ...previewAgentsDockPreferences, ...JSON.parse(localStorage.getItem(AGENTS_DOCK_KEY) ?? '{}') }; } catch { /* Defaults. */ }
const previewAgentsDockSnapshot = {
  agents: [
    { id: 'preview-active', title: 'Polish the new onboarding', projectName: 'PandaCode', provider: 'codex', model: 'gpt-5.6-sol', status: 'running', elapsedSeconds: 94 },
    { id: 'preview-approval', title: 'Build a responsive gallery', projectName: 'Gallery', provider: 'claude', model: 'sonnet', status: 'waiting-for-approval', elapsedSeconds: 327 },
    { id: 'preview-input', title: 'Prepare the release notes', projectName: 'Website', provider: 'pi', model: 'anthropic/sonnet', status: 'waiting-for-input', elapsedSeconds: 41 },
  ],
};
/** Named connections; secret values are dropped, only their names are kept, as on the native side. */
/** Pool accounts whose usage holds were cleared with Try now (`provider/id`). */
let previewPoolCleared: string[] = [];
/** When the preview's held account (the first connection) gets its weekly window back: the chip and its meter's reset agree. */
const previewHoldUntil = Date.now() + 86_400_000;
/** Connections made by Add account, signed out until their preview sign-in finishes. */
let previewSignedOut: string[] = [];
/** Sign-ins running in the preview, by connection id, with their pending step. */
const previewSignIns = new Map<string, number>();
function previewSignInDone(id: string): void {
  window.clearTimeout(previewSignIns.get(id)); previewSignIns.delete(id);
  previewSignedOut = previewSignedOut.filter(other => other !== id);
  setTimeout(() => emit('account-sign-in', { id, state: 'done' }), 0);
}
/** Bambooed (Settings → Agents → Providers): signed out until a preview sign-in finishes. `?bambooed=connected`
 * starts connected; the sign-in completes after `BAMBOOED_PREVIEW_DONE_MS` unless cancelled. */
let previewBambooedConnected = new URLSearchParams(location.search).get('bambooed') === 'connected';
let previewBambooedSignIn: number | undefined;
const BAMBOOED_PREVIEW_DONE_MS = 1500;
const PREVIEW_PANDADIVE_MODELS: ProviderModel[] = [
  { id: 'pandadive', name: 'PandaDive (Bambooed)', description: 'Drives an @app by sight on your monthly PandaDive steps', reasoningEfforts: [], defaultReasoningEffort: null, contextWindow: null },
  { id: 'pandadive-fast', name: 'PandaDive Super Fast (Bambooed)', description: 'Faster PandaDive on its own monthly allowance', reasoningEfforts: [], defaultReasoningEffort: null, contextWindow: null },
];
/** PandaDive's quota on the Bambooed card; `window.__pandadiveStep()` stands in for a step's live `pandadive-quota`. */
let previewPandaDiveQuota = { plan: 'plus', metered: false, monthlyLimit: 1800, monthlyUsed: 312, monthlyRemaining: 1488, pricePerStepUsd: 0.015, creditsUsd: 4.5, gpuCapReached: false,
  fast: { available: true, metered: false, monthlyLimit: 2500, monthlyUsed: 40, monthlyRemaining: 2460, maxStepsPerTask: 100, pricePerStepUsd: 0.008, gpuCapReached: false } };
(window as unknown as { __pandadiveStep: () => void }).__pandadiveStep = () => {
  previewPandaDiveQuota = { ...previewPandaDiveQuota, monthlyUsed: previewPandaDiveQuota.monthlyUsed + 1, monthlyRemaining: previewPandaDiveQuota.monthlyRemaining - 1 };
  emit('pandadive-quota', previewPandaDiveQuota);
};
// An if chain, not a switch: specs patch the first command switch in this file to record calls.
function previewBambooed(command: string): unknown {
  if (command === 'bambooed_status') return previewBambooedConnected
    ? { connected: true, signingIn: false, usage: { plan: 'plus', month: '2026-12', requests: 42, flagshipWordsUsed: 12400, flagshipWordsMonthly: 150000, flagshipWordsRemaining: 137600, creditsUsd: 4.5 }, pandadive: previewPandaDiveQuota }
    : { connected: false, signingIn: previewBambooedSignIn !== undefined };
  if (command === 'bambooed_sign_in_start') {
    if (previewBambooedSignIn !== undefined) throw new Error('A Bambooed sign-in is already running.');
    previewBambooedSignIn = window.setTimeout(() => {
      previewBambooedSignIn = undefined; previewBambooedConnected = true;
      emit('bambooed-sign-in', { state: 'done' });
    }, BAMBOOED_PREVIEW_DONE_MS);
    setTimeout(() => emit('bambooed-sign-in', { state: 'waiting' }), 0);
    return undefined;
  }
  if (command === 'bambooed_sign_in_cancel') {
    if (previewBambooedSignIn !== undefined) {
      window.clearTimeout(previewBambooedSignIn); previewBambooedSignIn = undefined;
      setTimeout(() => emit('bambooed-sign-in', { state: 'cancelled' }), 0);
    }
    return undefined;
  }
  if (command === 'bambooed_sign_out') { previewBambooedConnected = false; return undefined; }
  throw new Error(`Unknown preview command: ${command}`);
}
let previewConnections: import('./connections').ConnectionSnapshot = { connections: [], tasks: {}, pools: [], poolExcluded: [] };
/** Whether a Command Code connection carries its own API key, so it is a distinct account. */
function previewCommandCodeOwnKey(connection?: import('./connections').Connection): boolean {
  return Boolean(connection?.secretEnv.includes('COMMAND_CODE_API_KEY') || connection?.env.COMMAND_CODE_API_KEY?.trim());
}
function previewSaveConnection(input: { id?: string | null; provider: ProviderId; name: string; executable?: string | null; args?: string[]; env?: { name: string; value: string | null; secret: boolean }[]; configDir?: string | null }): import('./connections').ConnectionSnapshot {
  const name = String(input.name ?? '').trim();
  if (!name || name.length > 60) throw new Error('Give the connection a name of up to 60 characters.');
  if ((input.args ?? []).length > 32 || (input.args ?? []).some(arg => arg.includes('\0'))) throw new Error('Launch arguments must be non-empty, under 1024 characters and contain no NUL.');
  const existing = previewConnections.connections.find(c => c.id === input.id);
  if (input.id && !existing) throw new Error('This connection no longer exists.');
  const env = input.env ?? [];
  const next = { id: existing?.id ?? `connection-${Date.now().toString(36)}`, provider: existing?.provider ?? input.provider, name, executable: input.executable || null, args: input.args ?? [], env: Object.fromEntries(env.filter(v => !v.secret).map(v => [v.name, v.value ?? ''])), secretEnv: env.filter(v => v.secret).map(v => v.name), configDir: input.configDir || null, revision: (existing?.revision ?? 0) + 1 };
  // A blank key on edit keeps the saved secret, as the native side does.
  const keptKey = !previewCommandCodeOwnKey(next) && previewCommandCodeOwnKey(existing) && !next.secretEnv.includes('COMMAND_CODE_API_KEY') && !('COMMAND_CODE_API_KEY' in next.env);
  if (keptKey) next.secretEnv = [...next.secretEnv, 'COMMAND_CODE_API_KEY'];
  // One Command Code account per computer may rely on the default `command-code login`; a blank key keeps any saved one.
  const ownsKey = previewCommandCodeOwnKey(next);
  if (next.provider === 'commandcode' && !ownsKey && previewConnections.connections.some(c => c.provider === 'commandcode' && c.id !== next.id && !previewCommandCodeOwnKey(c))) {
    throw new Error('Only one Command Code account can use the default command-code login. Give this account its own Command Code API key.');
  }
  const connections = existing ? previewConnections.connections.map(c => c.id === next.id ? next : c) : [...previewConnections.connections, next];
  previewConnections = { ...previewConnections, connections };
  return previewConnections;
}
// Representative catalog fixtures only; the native app queries installed harnesses.
/** Another computer's smaller catalog (PandaCode Connect). */
const remoteProviders = (): Provider[] => ['claude', 'codex'].map(id => providers.find(p => p.id === id)!).map(p => ({ ...p, models: remoteCatalog(p.id) }));
function remoteCatalog(id: ProviderId): ProviderModel[] {
  if (id === 'claude') return ['sonnet', 'opus'].map(model => fallbackModel('claude', model));
  return id === 'codex' ? ['gpt-5-codex', 'gpt-5'].map(model => fallbackModel('codex', model)) : [];
}
const catalogs: Record<ProviderId, ProviderModel[]> = {
  // PandaDive rides the Local harness while Bambooed is connected (src-tauri/src/pandadive/turn.rs).
  get local() { return [...previewLocalProviderModels(), ...(previewBambooedConnected ? PREVIEW_PANDADIVE_MODELS : [])]; },
  // Recorded from `kilo acp` 7.3.41; efforts belong to its current model only.
  kilo: [
    { id: 'kilo/stealth/claude-sonnet-4.6', name: 'Kilo Gateway/Stealth: Claude Sonnet 4.6 (20% off)', description: '', reasoningEfforts: ['none', 'low', 'medium', 'high', 'xhigh', 'max'].map(id => ({ id, name: id, description: '' })), defaultReasoningEffort: 'none' },
    { id: 'kilo/anthropic/claude-sonnet-4.6', name: 'Kilo Gateway/Anthropic: Claude Sonnet 4.6', description: '' },
  ],
  // Recorded from `goose acp` 1.38.0; models follow the configured provider.
  goose: [{ id: 'anthropic/claude-sonnet-4', name: 'Claude Sonnet 4', description: '', reasoningEfforts: [{ id: 'off', name: 'Off', description: '' }, { id: 'low', name: 'Low', description: '' }, { id: 'medium', name: 'Medium', description: '' }, { id: 'high', name: 'High', description: '' }, { id: 'max', name: 'Max', description: '' }], defaultReasoningEffort: 'off' }],
  // Recorded from `qwen --acp` 0.29.0; effort is a thinking on/off toggle.
  qwen: [{ id: 'qwen3.7-max(openai)', name: 'qwen3.7-max(openai)', description: '', reasoningEfforts: [{ id: 'none', name: 'Thinking off', description: '' }, { id: 'default', name: 'Thinking on', description: '' }], defaultReasoningEffort: 'default' }],
  // Recorded from `letta-acp` 0.1.11; the live catalog is account-specific.
  letta: [{ id: 'auto', name: 'auto', description: '' }, { id: 'auto-fast', name: 'auto-fast', description: '' }],
  // Recorded from `fx acp` 0.0.18; models come from its gateway catalog.
  fx: [{ id: 'spacexai/grok-4.7', name: 'spacexai/grok-4.7', description: '', reasoningEfforts: ['auto', 'low', 'medium', 'high', 'xhigh'].map(id => ({ id, name: id, description: '' })), defaultReasoningEffort: 'auto' }],
  pi: [{ id: 'anthropic/claude-sonnet-4-5', name: 'Claude Sonnet 4.5', description: 'Sample Pi model.', reasoningEfforts: [{ id: 'low', name: 'Low', description: '' }, { id: 'high', name: 'High', description: '' }], contextWindow: 200000, maxOutputTokens: 64000 }],
  omp: [{ id: 'anthropic/claude-sonnet-4-5', name: 'Claude Sonnet 4.5', description: 'Sample omp model.', reasoningEfforts: [{ id: 'low', name: 'Low', description: '' }, { id: 'high', name: 'High', description: '' }], contextWindow: 200000 }],
  deepseek: [
    { id: 'deepseek-v4-flash', name: 'DeepSeek V4 Flash', description: 'Fast, low-cost default.', reasoningEfforts: [{ id: 'off', name: 'Off', description: 'No extended reasoning.' }, { id: 'low', name: 'Low', description: 'Light reasoning.' }, { id: 'high', name: 'High', description: 'Thorough reasoning. Recommended.' }, { id: 'max', name: 'Max', description: 'Maximum reasoning for the hardest tasks.' }], defaultReasoningEffort: 'high', contextWindow: 1000000, maxOutputTokens: 131072 },
    { id: 'deepseek-v4-pro', name: 'DeepSeek V4 Pro', description: 'Strongest DeepSeek model.', reasoningEfforts: [{ id: 'off', name: 'Off', description: 'No extended reasoning.' }, { id: 'low', name: 'Low', description: 'Light reasoning.' }, { id: 'high', name: 'High', description: 'Thorough reasoning. Recommended.' }, { id: 'max', name: 'Max', description: 'Maximum reasoning for the hardest tasks.' }], defaultReasoningEffort: 'high', contextWindow: 1000000 },
    { id: 'deepseek-v41-flash', name: 'DeepSeek V41 Flash', description: 'Updated Flash model.', reasoningEfforts: [{ id: 'off', name: 'Off', description: 'No extended reasoning.' }, { id: 'low', name: 'Low', description: 'Light reasoning.' }, { id: 'high', name: 'High', description: 'Thorough reasoning. Recommended.' }, { id: 'max', name: 'Max', description: 'Maximum reasoning for the hardest tasks.' }], defaultReasoningEffort: 'high', contextWindow: 1000000 },
    { id: 'deepseek-v4-flash-vision-exp', name: 'DeepSeek V4 Flash Vision Exp', description: 'Experimental image input.', reasoningEfforts: [{ id: 'off', name: 'Off', description: 'No extended reasoning.' }, { id: 'low', name: 'Low', description: 'Light reasoning.' }, { id: 'high', name: 'High', description: 'Thorough reasoning. Recommended.' }, { id: 'max', name: 'Max', description: 'Maximum reasoning for the hardest tasks.' }], defaultReasoningEffort: 'high', contextWindow: 1000000 },
  ],
  commandcode: [
    { id: 'deepseek/deepseek-v4.1-flash', name: 'DeepSeek V4.1 Flash', description: 'fast hybrid-attention reasoning', reasoningEfforts: [{ id: 'off', name: 'Off', description: '' }, { id: 'low', name: 'Low', description: '' }, { id: 'high', name: 'High', description: '' }, { id: 'max', name: 'Max', description: '' }], defaultReasoningEffort: 'max' },
    { id: 'claude-sonnet-5-5', name: 'Claude Sonnet 5.5', description: 'best combo of speed & intelligence (recommended)' },
    { id: 'gpt-6-luna', name: 'GPT-6 Luna', description: 'most efficient OpenAI model for focused, high-volume tasks' },
    { id: 'moonshotai/Kimi-K3', name: 'Kimi K3', description: 'long-horizon coding & knowledge work with 1M context' },
  ],
  // Recorded from `cline --acp` 3.0.73; efforts are its --thinking levels.
  cline: ['anthropic/claude-sonnet-5.5', 'anthropic/claude-opus-5.5', 'openai/gpt-6-sol'].map((id, index) => ({ id, name: ['Claude Sonnet 5.5', 'Claude Opus 5.5', 'GPT-6 Sol'][index], description: '', reasoningEfforts: ['none', 'low', 'medium', 'high', 'xhigh'].map(effort => ({ id: effort, name: effort === 'xhigh' ? 'Extra high' : effort[0].toUpperCase() + effort.slice(1), description: '' })) })),
  'github-copilot': [{ id: 'default', name: 'Default', description: 'Use the model configured in GitHub Copilot CLI.' }],
  // Recorded from `devin acp` 3000.11.216: each model lists its own thinking levels.
  devin: ([
    ['adaptive', 'Adaptive', [], ''], ['swe-2-high', 'SWE-2', ['medium', 'high', 'max'], 'high'],
    ['claude-opus-5-5-medium', 'Claude Opus 5.5', ['low', 'medium', 'high', 'xhigh', 'max'], 'medium'],
    ['gpt-6-sol-medium', 'GPT-6 Sol', ['none', 'low', 'medium', 'high', 'xhigh', 'max'], 'medium'],
    ['glm-5-2', 'GLM-5.2 High', ['none', 'high', 'max'], 'high'],
    ['fusion-claude-opus-5-5-medium-sidekick-swe-2-medium', 'Fusion (Claude Opus 5.5 Medium + SWE-2 Medium)', ['low', 'medium', 'high', 'xhigh', 'max'], 'medium'],
  ] as [string, string, string[], string][]).map(([id, name, efforts, effort]) => ({ id, name, description: id === 'glm-5-2' ? 'Text only' : '', reasoningEfforts: efforts.map(value => ({ id: value, name: value === 'xhigh' ? 'Extra high' : value[0].toUpperCase() + value.slice(1), description: '' })), ...(effort ? { defaultReasoningEffort: effort } : {}) })),
  hermes: [
    { id: 'default', name: 'Default model', description: 'Uses the model configured in Hermes (~/.hermes/config.yaml).' },
    { id: 'nous/hermes-3-llama-3.1-405b', name: 'Hermes 3 Llama 3.1 405B', description: 'Flagship open-weights model fine-tuned by Nous Research.' },
    { id: 'anthropic/claude-sonnet-4', name: 'Claude Sonnet 4', description: 'Sample Hermes provider model.' },
    // A long catalog (over the team limit of 10) for Settings → Model routing.
    ...Array.from({ length: 12 }, (_, i) => ({ id: `nous/sample-${i + 1}`, name: `Nous Sample ${i + 1}`, description: 'Sample Hermes provider model.' })),
  ],
  // Shaped like `cursor-agent acp`'s parameterized catalog: each base model lists its own thinking levels.
  cursor: ([
    ['default', 'Default', [], '', 0], ['auto-smart', 'Auto', [], '', 0],
    ['composer-2.5', 'Composer 2.5', [], '', 0],
    ['claude-opus-5', 'Claude Opus 5', ['low', 'medium', 'high', 'xhigh', 'max'], 'high', 200000],
    ['gpt-5.5', 'GPT-5.5', ['none', 'low', 'medium', 'high', 'extra-high'], 'medium', 272000],
  ] as [string, string, string[], string, number][]).map(([id, name, efforts, effort, context]) => ({ id, name, description: id === 'default' ? 'Use the model last chosen in Cursor.' : '', reasoningEfforts: efforts.map(value => ({ id: value, name: value === 'xhigh' || value === 'extra-high' ? 'Extra High' : value[0].toUpperCase() + value.slice(1), description: '' })), ...(effort ? { defaultReasoningEffort: effort } : {}), ...(context ? { contextWindow: context } : {}) })),
  // Sample Vibe ACP model-specific thinking options, including the configured default.
  vibe: ([
    ['default', 'Default', ['low', 'high', 'max']],
    ['zai-glm-5-3', 'GLM 5.3', ['low', 'high', 'max']],
    ['mistral-large-4-0', 'Mistral Large 4', ['low', 'medium', 'high']],
    ['deepseek-v4-1-flash-1017', 'DeepSeek V4.1 Flash', ['off', 'low', 'high', 'max']],
  ] as [string, string, string[]][]).map(([id, name, efforts]) => ({
    id, name, description: id === 'default' ? 'Use the model configured in Mistral Vibe.' : '',
    reasoningEfforts: efforts.map(value => ({ id: value, name: value[0].toUpperCase() + value.slice(1), description: '' })),
    defaultReasoningEffort: 'high',
  })),
  muse: ['muse-wonder-1.0', 'muse-spark-1.3'].map(id => ({ id, name: id, description: '', reasoningEfforts: ['minimal', 'low', 'medium', 'high', 'xhigh', 'max'].map(effort => ({ id: effort, name: effort === 'xhigh' ? 'Extra high' : effort[0].toUpperCase() + effort.slice(1), description: '' })), defaultReasoningEffort: 'high', contextWindow: 1007997 })),
  opencode: openCodePreviewModels,
  glm: [
    { id: 'glm-5.3', name: 'GLM-5.3', description: 'Current flagship. Availability depends on your plan.' },
    { id: 'glm-5.3-flash', name: 'GLM-5.3-Flash', description: 'Fast, low-cost tier. Availability depends on your plan.' },
    { id: 'glm-5.3[1m]', name: 'GLM-5.3 · 1M context', description: 'Flagship with the extended 1M-token context window. Availability depends on your plan.' },
    { id: 'glm-5.3-flash[1m]', name: 'GLM-5.3-Flash · 1M context', description: 'Fast tier with the extended 1M-token context window. Availability depends on your plan.' },
    { id: 'glm-5-turbo', name: 'GLM-5-Turbo', description: 'Fast general-purpose model. Availability depends on your plan.' },
  ],
  mimo: [
    { id: 'mimo-v2.6-pro', name: 'MiMo-V2.6-Pro', description: 'Flagship. Token Plan and pay-as-you-go. Availability depends on your plan.' },
    { id: 'mimo-v2.6-pro[1m]', name: 'MiMo-V2.6-Pro · 1M context', description: 'Flagship with the extended 1M-token context window. Availability depends on your plan.' },
    { id: 'mimo-v2.6-flash', name: 'MiMo-V2.6-Flash', description: 'Fast and a third of Pro\'s credit cost. Availability depends on your plan.' },
  ],
  // Sample of providers::alibaba::models, including the distinct model variants.
  alibaba: [
    { id: 'qwen3.8-max', name: 'Qwen3.8-Max', description: 'Qwen flagship. Availability depends on your plan.' },
    { id: 'qwen3.8-flash', name: 'Qwen3.8-Flash', description: 'Fast Qwen model; used for background work. Availability depends on your plan.' },
    { id: 'qwen4-max', name: 'Qwen4-Max', description: 'Stable Qwen4 flagship. Availability depends on your plan.', reasoningEfforts: [{ id: 'low', name: 'Low', description: '' }, { id: 'high', name: 'High', description: '' }, { id: 'xhigh', name: 'Extra high', description: '' }], defaultReasoningEffort: 'high' },
    { id: 'qwen4-max-preview', name: 'Qwen4-Max-Preview', description: 'Preview. Retires after November 25, 2026 (UTC+8). Availability depends on your plan.' },
    { id: 'deepseek-v4.1-flash', name: 'DeepSeek-V4.1-Flash', description: 'Fast DeepSeek on Token Plan. Availability depends on your plan.' },
    { id: 'deepseek-v4.1-flash-1017', name: 'DeepSeek-V4.1-Flash-1017', description: 'October 17 snapshot of DeepSeek-V4.1-Flash. Availability depends on your plan.' },
  ],
  antigravity: [{ id: 'default', name: 'Server default', description: 'Connect the Antigravity ACP server to load models.' }],
  claude: [
    { id: 'sonnet', name: 'Claude Sonnet 5', description: 'Sample Claude Code model metadata.', reasoningEfforts: ['low', 'medium', 'high'].map(id => ({ id, name: id[0].toUpperCase() + id.slice(1), description: `Sample ${id} effort.` })), defaultReasoningEffort: 'medium', contextWindow: 200000 },
    { id: 'opus', name: 'Claude Opus 5', description: 'Sample Claude Code model metadata.', reasoningEfforts: ['low', 'medium', 'high', 'max'].map(id => ({ id, name: id[0].toUpperCase() + id.slice(1), description: `Sample ${id} effort.` })), contextWindow: 1000000, speedTiers: [{ id: 'fast', name: 'Fast', description: 'Claude Code fast mode: faster output at a higher price.' }] },
    { id: 'haiku', name: 'Claude Haiku 4.5', description: 'Sample Claude Code model metadata.', contextWindow: 200000 },
  ],
  codex: [
    { id: 'gpt-6-astra', name: 'GPT-6-Astra', description: 'Sample Codex model metadata.', reasoningEfforts: ['low', 'medium', 'high', 'xhigh'].map(id => ({ id, name: id === 'xhigh' ? 'Extra high' : id[0].toUpperCase() + id.slice(1), description: `Sample ${id} effort.` })), defaultReasoningEffort: 'medium', contextWindow: 400000, speedTiers: [{ id: 'priority', name: 'Fast', description: '1.5x speed' }, { id: 'ultrafast', name: 'Ultra Fast', description: 'Sample experimental tier.' }] },
    { id: 'gpt-5.6-sol', name: 'GPT-5.6-Sol', description: 'Sample Codex model metadata.', reasoningEfforts: ['low', 'medium', 'high'].map(id => ({ id, name: id[0].toUpperCase() + id.slice(1), description: `Sample ${id} effort.` })) },
  ],
  kimi: [{ id: 'kimi-code/k3', name: 'K3', description: 'Sample configured Kimi model.', reasoningEfforts: [{ id: 'on', name: 'On', description: 'Enable thinking.' }, { id: 'off', name: 'Off', description: 'Disable thinking.' }], contextWindow: 256000 }],
  // Mirrors the initialize modelState that `grok agent stdio` advertises.
  grok: [
    { id: 'grok-4.7', name: 'Grok 4.7', description: 'Frontier model for agentic coding.', reasoningEfforts: [{ id: 'low', name: 'Low', description: 'Fastest responses. Best for simple tasks.' }, { id: 'medium', name: 'Medium', description: 'Strong quality with a faster turnaround.' }, { id: 'high', name: 'High', description: 'Thorough reasoning and quality. Recommended.' }, { id: 'xhigh', name: 'Extra High', description: 'Maximum reasoning for the hardest tasks.' }], defaultReasoningEffort: 'high', contextWindow: 500000 },
    { id: 'grok-4.7-build-fast', name: 'Grok 4.7 Fast', description: 'Fast variant. 2x the price.', reasoningEfforts: [{ id: 'low', name: 'Low', description: 'Fastest responses.' }, { id: 'high', name: 'High', description: 'Thorough reasoning and quality.' }], defaultReasoningEffort: 'high', contextWindow: 500000 },
  ],
  // Mirrors the session/create settings snapshot recorded from zcode app-server 3.16.3.
  zcode: [
    { id: 'zcproxy/GLM-5.3', name: 'zcproxy/GLM-5.3', description: 'OmniRouter', reasoningEfforts: ['low', 'high', 'max'].map(effort => ({ id: effort, name: effort[0].toUpperCase() + effort.slice(1), description: '' })), defaultReasoningEffort: 'max', contextWindow: 200000, maxOutputTokens: 131072 },
    { id: 'zcproxy/GLM-5.3-Flash', name: 'zcproxy/GLM-5.3-Flash', description: 'OmniRouter', reasoningEfforts: ['low', 'high', 'max'].map(effort => ({ id: effort, name: effort[0].toUpperCase() + effort.slice(1), description: '' })), defaultReasoningEffort: 'max', contextWindow: 200000, imageInput: true },
  ],
};
// `?bench=diff` (or localStorage `pandacode.bench` = `diff`) adds synthetic, deterministic
// patches of known size for tests/diff-perf.spec.ts; other runs never see them.
const benchDiffs = typeof location !== 'undefined' && (new URLSearchParams(location.search).get('bench') === 'diff' || localStorage.getItem('pandacode.bench') === 'diff');
const BENCH_LINES: Record<string, (n: number, word: string) => string> = {
  ts: (n, w) => [`export function ${w}${n}(input: ${w[0].toUpperCase()}${w.slice(1)}Options): number {`, `  const ${w} = input.items.filter(item => item.weight > ${n % 17});`, `  if (!${w}.length) return ${n};`, `  return ${w}.reduce((total, item) => total + item.weight * ${n % 9 + 1}, 0);`, `}`, `// ${w} keeps the index warm between keystrokes (${n})`, `const ${w}Cache = new Map<string, ${w[0].toUpperCase()}${w.slice(1)}Entry>();`][n % 7],
  rs: (n, w) => [`pub fn ${w}_${n}(input: &[u32]) -> u64 {`, `    let ${w}: u64 = input.iter().map(|v| *v as u64 * ${n % 9 + 1}).sum();`, `    if ${w} > ${n} { return ${w}; }`, `    ${w}.saturating_sub(${n % 13})`, `}`, `// ${w} runs on the background pool (${n})`][n % 6],
  css: (n, w) => [`.${w}-${n} {`, `  padding: ${n % 12}px ${n % 7}px;`, `  color: rgb(var(--accent-rgb) / 0.${n % 9 + 1});`, `  border-radius: var(--ds-control-radius);`, `}`][n % 5],
  json: (n, w) => `  "${w}${n}": { "weight": ${n % 97}, "enabled": ${n % 2 === 0}, "label": "${w} ${n}" },`,
  md: (n, w) => [`## ${w[0].toUpperCase()}${w.slice(1)} ${n}`, ``, `The ${w} step runs after indexing and takes about ${n % 40} ms on a warm cache.`, `- Keep ${w} under ${n % 9 + 1} passes`, `- See \`${w}${n}()\` for details`][n % 5],
};
const BENCH_WORDS = ['search', 'index', 'render', 'token', 'cache', 'query', 'layout', 'stream', 'parse', 'merge'];
/** One file of `changed` added+removed lines in hunks of ~40, from a fixed seed so every run gets the same bytes. */
function benchPatch(path: string, lang: string, changed: number, seed: number): string {
  let state = seed >>> 0;
  const random = () => { state = (state * 1664525 + 1013904223) >>> 0; return state / 2 ** 32; };
  const line = () => BENCH_LINES[lang](Math.floor(random() * 10_000), BENCH_WORDS[Math.floor(random() * BENCH_WORDS.length)]);
  const out = [`diff --git a/${path} b/${path}`, 'index 64d221a..0e6c9ef 100644', `--- a/${path}`, `+++ b/${path}`];
  let oldLine = 1, newLine = 1, left = changed;
  while (left > 0) {
    const size = Math.min(left, 40), body: string[] = [];
    let oldCount = 0, newCount = 0;
    for (let i = 0; i < 3; i++, oldCount++, newCount++) body.push(' ' + line());
    for (let done = 0; done < size;) {
      const run = Math.min(size - done, 1 + Math.floor(random() * 6)), kind = random();
      for (let i = 0; i < run; i++) {
        if (kind < 0.4) { body.push('-' + line()); oldCount++; } else if (kind < 0.8) { body.push('+' + line()); newCount++; } else { body.push(' ' + line()); oldCount++; newCount++; }
      }
      if (kind < 0.8) done += run;
    }
    for (let i = 0; i < 3; i++, oldCount++, newCount++) body.push(' ' + line());
    out.push(`@@ -${oldLine},${oldCount} +${newLine},${newCount} @@`, ...body);
    oldLine += oldCount + 20; newLine += newCount + 20; left -= size;
  }
  return out.join('\n') + '\n';
}
// Sizes are changed lines; with context the patches are ~47, ~1.1k, ~4k, ~30k and ~3k lines.
const BENCH_DIFFS: Record<string, () => string> = {
  'bench/small.ts': () => benchPatch('bench/small.ts', 'ts', 30, 1),
  'bench/medium.ts': () => benchPatch('bench/medium.ts', 'ts', 800, 2),
  'bench/large.ts': () => benchPatch('bench/large.ts', 'ts', 2800, 3),
  'bench/huge.ts': () => benchPatch('bench/huge.ts', 'ts', 21_200, 4),
  'bench/multi': () => Array.from({ length: 10 }, (_, i) => { const lang = ['ts', 'rs', 'css', 'json', 'md'][i % 5]; return benchPatch(`bench/multi/file-${i}.${lang}`, lang, 200, 10 + i); }).join(''),
};
// Production builds have no /src/preview.ts to import, so the benchmark reads patches here.
if (benchDiffs) (window as any).__benchDiffs = BENCH_DIFFS;
// `&benchFiles=bench/large.ts,bench/small.ts` lists only those bench files in git status.
const benchListed = new URLSearchParams(typeof location !== 'undefined' ? location.search : '').get('benchFiles')?.split(',') ?? Object.keys(BENCH_DIFFS);
let git: GitStatus = { branch: 'feat/instant-search', isRepo: true, files: [{ path: 'src/components/search.ts', index: ' ', working: 'M' }, { path: 'src/lib/search-index.ts', index: '?', working: '?' }, { path: 'src/components/search.test.ts', index: ' ', working: 'M' }, ...(benchDiffs ? benchListed.filter(path => BENCH_DIFFS[path]).map(path => ({ path, index: ' ', working: 'M' })) : [])] };
const worktreeGit = new Map<string, GitStatus>();
const previewBranches = new Set<string>(), pushedBranches = new Set<string>(['feat/instant-search']), mergedBranches = new Set<string>();
function checkoutGit(sessionId: unknown): GitStatus {
  const path = sessionId ? session(sessionId).worktreePath : null;
  if (!path) return git;
  const checkout = worktreeGit.get(path);
  if (!checkout) throw new Error('Worktree folder is unavailable.');
  return checkout;
}
/** Mirrors the native naming rules so the browser preview exercises the same paths. */
function previewWorktree(source: Session, args: Record<string, any>): { path: string; branch: string } {
  const parent = projects.find(p => p.id === source.projectId)!;
  const name = String(args.branch ?? '').trim();
  if (!name || name.length > 120 || name.includes('..') || !/^[A-Za-z0-9_/-]+$/.test(name)) throw new Error('Use a branch name with letters, numbers, hyphens, underscores, and slashes');
  const branch = /^(codex|pandacode|kingcode)\//.test(name) ? name : 'pandacode/' + name;
  const exists = previewBranches.has(branch);
  if (args.existing && !exists) throw new Error(`Branch ${branch} does not exist yet. Create it instead.`);
  if (!args.existing && exists) throw new Error(`Branch ${branch} already exists. Use the existing branch or choose another name.`);
  if (args.base && !args.existing && !['main', 'release/1.4', git.branch, ...previewBranches].includes(String(args.base))) throw new Error(`Start point ${args.base} was not found.`);
  const path = parent.path + '-worktrees/' + branch.replaceAll('/', '-');
  if (sessions.some(s => s.worktreePath === path && worktreeGit.has(path))) throw new Error('Worktree destination already exists; choose a different branch');
  previewBranches.add(branch);
  worktreeGit.set(path, { branch, isRepo: true, files: [] });
  return { path, branch };
}
// Multi-folder projects: every project starts with its own single folder, as the native
// store seeds one row per project; ?folders adds the sample's two more for project-1.
const showFolders = typeof location !== 'undefined' && new URLSearchParams(location.search).has('folders');
const previewFolders = new Map<string, ProjectFolder[]>();
const folderLabel = (path: string): string => path.split('/').pop() || path;
const foldersFor = (projectId: unknown): ProjectFolder[] => {
  const id = String(projectId);
  let folders = previewFolders.get(id);
  if (!folders) {
    const project = projects.find(p => p.id === id);
    if (!project) throw new Error('This project no longer exists.');
    folders = [{ path: project.path, position: 0, isPrimary: true }];
    previewFolders.set(id, folders);
  }
  return folders;
};
const foldersOut = (projectId: unknown): ProjectFolder[] => foldersFor(projectId).map(folder => ({ ...folder }));
if (showFolders) {
  const orbit = projects.find(p => p.id === 'project-1')!.path;
  previewFolders.set('project-1', [
    { path: orbit, position: 0, isPrimary: true },
    { path: `${orbit}-web`, position: 1, isPrimary: false },
    { path: `${orbit}-docs`, position: 2, isPrimary: false },
  ]);
  // The primary repository's pull request mirrors into the task, as the native single-link readers serve it.
  const sample = sessions.find(s => s.id === 'session-1');
  if (sample) sample.pullRequest = { kind: 'pull', number: 130, url: 'https://github.com/orbit-labs/orbit/pull/130', title: 'Debounce library search', state: 'open', checkedAt: now };
}
// One status group per sample folder: the primary repository, the web repository,
// and the plain docs folder that reports nothing. A task's worktree puts every
// repository on the same branch, as the native worktree creation does.
const folderRepos = (task: Session, primary: GitStatus): RepoStatusInfo[] => foldersOut(task.projectId).map((folder, index) => index === 0
  ? { label: folderLabel(folder.path), branch: primary.branch, ahead: 1, behind: 0, files: primary.files }
  : index === 1
    ? { label: folderLabel(folder.path), branch: task.worktreePath ? primary.branch : 'main', ahead: 0, behind: task.worktreePath ? 2 : 0, files: [{ path: 'src/refresh-button.tsx', index: ' ', working: 'M' }, { path: 'package.json', index: '?', working: '?' }] }
    : { label: folderLabel(folder.path), branch: '', ahead: 0, behind: 0, files: [] });
/** The flat per-repository entries a worktree command reply carries beside its
 * primary payload: the primary first, then the ?folders sample's web repository,
 * which rides the task's branch beside its own checkout. */
const worktreeRepos = (task: Session, primary: unknown): { label: string; result?: unknown; error?: string }[] => {
  const folders = foldersOut(task.projectId);
  const repos: { label: string; result?: unknown; error?: string }[] = [{ label: folderLabel(folders[0].path), result: primary }];
  if (showFolders && task.projectId === 'project-1' && task.worktreePath && task.worktreeBranch) {
    const web = folders.find(f => !f.isPrimary && f.path.endsWith('-web'));
    if (web) repos.push({ label: folderLabel(web.path), result: primary });
  }
  return repos;
};
/** A tiny GitHub for the browser preview: one connected repository and a few issues.
 * The ?folders sample's web repository joins under its own 'orbit-web' namespace so its
 * linked pull request (#57) serves detail and diff without touching the primary's lists. */
const previewClones = new Map<string, string>();
const previewGithub = (() => {
  const repos: Record<string, { nameWithOwner: string; defaultBranch: string; url: string }> = {
    'project-1': { nameWithOwner: 'orbit-labs/orbit', defaultBranch: 'main', url: 'https://github.com/orbit-labs/orbit' },
    ...(showFolders ? { 'orbit-web': { nameWithOwner: 'orbit-labs/orbit-web', defaultBranch: 'main', url: 'https://github.com/orbit-labs/orbit-web' } } : {}),
  };
  const issues = [
    { projectId: 'project-1', number: 128, title: 'Search index rebuilds on every keystroke', body: 'Typing in the search box feels sluggish.\n\nSteps:\n1. Open the library view\n2. Type quickly\n\nThe index is recreated per input event.', state: 'open', labels: ['bug', 'performance'], assignees: ['you'], updatedAt: new Date(now - 3600_000).toISOString(), author: 'mara' },
    { projectId: 'project-1', number: 131, title: 'Keyboard shortcut cheat sheet', body: 'Add a `?` overlay listing shortcuts.', state: 'open', labels: ['enhancement'], assignees: [], updatedAt: new Date(now - 86400_000).toISOString(), author: 'devon' },
    { projectId: 'project-1', number: 97, title: 'Dark mode contrast for muted text', body: 'Muted text fails WCAG AA on the charcoal surfaces.', state: 'open', labels: ['design'], assignees: ['you'], updatedAt: new Date(now - 2 * 86400_000).toISOString(), author: 'you' },
  ];
  const pulls: { projectId: string; number: number; title: string; body: string; base: string; head: string }[] = [
    { projectId: 'project-1', number: 130, title: 'Debounce library search', body: '', base: 'main', head: 'feat/debounce' },
    ...(showFolders ? [{ projectId: 'orbit-web', number: 57, title: 'Refresh button polish', body: 'Polishes the refresh button states.', base: 'main', head: 'main' }] : []),
  ];
  let next = 200;
  const url = (projectId: string, kind: 'issue' | 'pull', number: number) => `${repos[projectId]?.url}/${kind === 'pull' ? 'pull' : 'issues'}/${number}`;
  return {
    pulls,
    status(projectId: string) { return { installed: true, version: '2.62.0', authenticated: true, login: 'you', repo: repos[projectId] ?? null, error: repos[projectId] ? null : null }; },
    nextNumber(_projectId: string) { return ++next; },
    search(projectId: string, query: string) {
      const q = query.trim().replace(/^#/, '').toLocaleLowerCase();
      const numeric = /^\d+$/.test(q) ? Number(q) : null;
      const match = (number: number, title: string) => numeric != null ? String(number).startsWith(q) : !q || title.toLocaleLowerCase().includes(q);
      return [
        ...issues.filter(i => i.projectId === projectId && match(i.number, i.title)).map(i => ({ kind: 'issue', number: i.number, title: i.title, state: i.state, url: url(projectId, 'issue', i.number), author: i.author })),
        ...pulls.filter(p => p.projectId === projectId && match(p.number, p.title)).map(p => ({ kind: 'pull', number: p.number, title: p.title, state: 'open', url: url(projectId, 'pull', p.number), author: 'you' })),
      ].slice(0, 20);
    },
    issues(projectId: string, filter: { assignedToMe?: boolean; label?: string; query?: string }) {
      const q = (filter.query ?? '').trim().toLocaleLowerCase();
      return issues.filter(i => i.projectId === projectId && (!filter.assignedToMe || i.assignees.includes('you')) && (!filter.label || i.labels.includes(filter.label)) && (!q || i.title.toLocaleLowerCase().includes(q) || i.body.toLocaleLowerCase().includes(q)))
        .map(i => ({ number: i.number, title: i.title, body: i.body, state: i.state, url: url(projectId, 'issue', i.number), labels: i.labels, assignees: i.assignees, updatedAt: i.updatedAt }));
    },
    resolve(projectId: string, numbers: number[]) {
      return [...new Set(numbers)].slice(0, 5).flatMap(number => {
        const issue = issues.find(i => i.projectId === projectId && i.number === number);
        if (issue) return [{ kind: 'issue', number, title: issue.title, state: issue.state, url: url(projectId, 'issue', number), author: issue.author, body: issue.body, labels: issue.labels, truncated: false }];
        const pull = pulls.find(p => p.projectId === projectId && p.number === number);
        return pull ? [{ kind: 'pull', number, title: pull.title, state: 'open', url: url(projectId, 'pull', number), author: 'you', body: pull.body, labels: [], truncated: false }] : [];
      });
    },
    diff: 'diff --git a/src/lib/search-index.ts b/src/lib/search-index.ts\nindex 3f2a1c0..9b8e7d4 100644\n--- a/src/lib/search-index.ts\n+++ b/src/lib/search-index.ts\n@@ -1,4 +1,6 @@\n-export function buildIndex(items: string[]) {\n+const cache = new WeakMap<string[], Map<string, number[]>>();\n+export function buildIndex(items: string[]) {\n+  const hit = cache.get(items); if (hit) return hit;\n   const index = new Map<string, number[]>();\n   items.forEach((item, i) => index.set(item, [i]));\n   return index;\ndiff --git a/src/components/search.ts b/src/components/search.ts\nindex 1111111..2222222 100644\n--- a/src/components/search.ts\n+++ b/src/components/search.ts\n@@ -3 +3 @@\n-input.addEventListener(\'input\', rebuild);\n+input.addEventListener(\'input\', debounce(rebuild, 120));\n',
    merged: new Map<string, string>(),
    detail(projectId: string, number: number) {
      const pull = pulls.find(p => p.projectId === projectId && p.number === number);
      const at = (hours: number) => new Date(now - hours * 3600_000).toISOString();
      const mergedAt = this.merged.get(`${projectId}:${number}`) ?? '';
      return {
        number, title: pull?.title ?? `Pull request ${number}`, body: pull?.body || 'Reuses **one** search index per dataset.\n\n- Debounces input\n- Caches the index', bodyTruncated: false,
        state: mergedAt ? 'merged' : 'open', url: url(projectId, 'pull', number), author: 'you', base: pull?.base ?? 'main', head: pull?.head ?? 'feat/instant-search',
        additions: 4, deletions: 2, changedFiles: 2, createdAt: at(3), updatedAt: at(1), mergedAt, mergeable: 'mergeable', reviewDecision: 'approved', labels: ['performance'],
        checks: [{ name: 'CI / test', state: 'success', url: 'https://github.com/orbit-labs/orbit/actions/runs/1' }, { name: 'CI / lint', state: 'pending', url: '' }],
        files: [{ path: 'src/lib/search-index.ts', additions: 3, deletions: 1 }, { path: 'src/components/search.ts', additions: 1, deletions: 1 }],
        commits: [{ oid: 'a1b2c3d', headline: 'Cache the search index', author: 'you', date: at(3) }, { oid: 'e4f5a6b', headline: 'Debounce search input', author: 'you', date: at(2) }],
        timeline: [{ kind: 'comment', author: 'mara', body: 'Feels instant now.', state: '', createdAt: at(2) }, { kind: 'review', author: 'devon', body: '', state: 'approved', createdAt: at(1) }],
      };
    },
    refresh(projectId: string, link: NonNullable<Session['issue']>) {
      const issue = issues.find(i => i.projectId === projectId && i.number === link.number);
      return { ...link, title: issue?.title ?? link.title, state: issue?.state ?? link.state, checkedAt: Date.now() };
    },
  };
})();
/** A pretend iOS Simulator: two devices and a drawn home screen that answers taps. */
const previewVm = createPreviewVm();
const previewDesigns = new Map<string, ReturnType<typeof createPreviewDesign>>();
type PreviewDesignRoute = { projectId?: string; sessionId?: string | null };
function previewDesignRoute({ projectId, sessionId }: PreviewDesignRoute) {
  const project = projects.find(project => project.id === projectId);
  if (!project) throw new Error('Unknown design project.');
  const session = sessionId == null ? undefined : sessions.find(session => session.id === sessionId && session.projectId === project.id);
  if (sessionId != null && !session) throw new Error('Unknown design session for this project.');
  if (session?.remoteDevice) throw new Error(`This task runs on ${session.remoteDevice.name}.`);
  // As native Store::raw_workspace_root: a cloud task's files are on its cloud machine, never in this checkout.
  if (session?.cloud) throw new Error('This task runs on a cloud machine; its files are not on this computer.');
  const worktreePath = session?.worktreePath;
  if (worktreePath && !worktreeGit.has(worktreePath)) throw new Error('Worktree folder is unavailable.');
  const checkout = worktreePath || project.path;
  const key = worktreePath ? `worktree:${checkout}` : JSON.stringify([project.id, checkout]);
  return { key, checkout, session };
}
function previewDesignFor(args: PreviewDesignRoute & { expectedCheckout?: string }, writing = false) {
  const { key, checkout, session } = previewDesignRoute(args);
  if (writing) assertDesignWritable(session?.archived);
  let design = previewDesigns.get(key);
  if (!design) { design = createPreviewDesign(); previewDesigns.set(key, design); }
  const { expectedCheckout } = args;
  if (expectedCheckout !== undefined && expectedCheckout !== (expectedCheckout.startsWith('preview:') ? design.checkoutId : checkout)) {
    throw new Error('Design checkout changed. Refresh Studio before editing.');
  }
  return design;
}
// Simulate replacement in place while keeping the same project, thread and path.
(window as Window & {
  __previewReplaceDesignCheckout?: (route: PreviewDesignRoute) => void;
  __previewSwapDesignBranch?: (route: PreviewDesignRoute, next: { boards?: Record<string, { x: number; y: number; width?: number; group?: string; theme?: 'light' | 'dark'; sessionId?: string }>; files?: Record<string, string> }) => void;
  __previewSetBranchDesign?: (route: PreviewDesignRoute, branch: string, next: { boards?: Record<string, { x: number; y: number; width?: number; group?: string; theme?: 'light' | 'dark'; sessionId?: string }>; files?: Record<string, string> }) => void;
}).__previewReplaceDesignCheckout = route => {
  previewDesigns.set(previewDesignRoute(route).key, createPreviewDesign());
};
(window as Window & { __previewSetArtboardReadError?: (route: PreviewDesignRoute, name: string, error: string) => void }).__previewSetArtboardReadError =
  (route, name, error) => previewDesignFor(route).setArtboardReadError(name, error);
const previewBranchDesign = new Map<string, { boards?: Record<string, { x: number; y: number; width?: number; group?: string; theme?: 'light' | 'dark'; sessionId?: string }>; files?: Record<string, string> }>();
(window as Window & { __previewSwapDesignBranch?: (route: PreviewDesignRoute, next: { boards?: Record<string, { x: number; y: number; width?: number; group?: string; theme?: 'light' | 'dark'; sessionId?: string }>; files?: Record<string, string> }) => void }).__previewSwapDesignBranch = (route, next) => {
  previewDesignFor(route).swapBranchState(next);
};
(window as Window & { __previewSetBranchDesign?: (route: PreviewDesignRoute, branch: string, next: { boards?: Record<string, { x: number; y: number; width?: number; group?: string; theme?: 'light' | 'dark'; sessionId?: string }>; files?: Record<string, string> }) => void }).__previewSetBranchDesign = (route, branch, next) => {
  previewBranchDesign.set(`${previewDesignRoute(route).key}\u0000${branch}`, structuredClone(next));
};
const previewSkills = createPreviewSkills();
const previewSkillManager = createPreviewSkillManager({ library: previewSkills });
const previewCloud = createPreviewCloud((name, event) => emit(name, event));
/** Each preview cloud preparation step takes this long; tests can watch the stages go by. */
const CLOUD_STEP_MS = 400;
function cloudStage(s: Session, stage: NonNullable<Session['cloud']>['stage'], detail: string | null = null): void {
  if (!s.cloud) return;
  s.cloud = { ...s.cloud, stage, detail };
  emit('cloud-agent://progress', { sessionId: s.id, stage, detail });
  emit('sessions-changed', {});
}
const previewSimulator = (() => {
  const devices: { udid: string; name: string; runtime: string; state: string; family: string; deviceType: string; platform?: string; duo?: boolean }[] = [
    { udid: '3720D4A0-B8C5-4DAC-9425-6A4685BC533E', name: 'iPhone 17 Pro', runtime: 'iOS 26.2', state: 'Booted', family: 'phone', deviceType: 'com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro' },
    { udid: '5B7E2C1A-0D3F-4E8B-9A61-2F4C8D7E9B10', name: 'iPad Air 11-inch (M3)', runtime: 'iOS 26.2', state: 'Shutdown', family: 'pad', deviceType: 'com.apple.CoreSimulator.SimDeviceType.iPad-Air-11-inch-M3' },
    { udid: '6C1D3E2F-1A2B-4C3D-8E9F-0A1B2C3D4E5F', name: 'iPhone Air', runtime: 'iOS 26.2', state: 'Shutdown', family: 'phone', deviceType: 'com.apple.CoreSimulator.SimDeviceType.iPhone-Air' },
    { udid: '7D2E4F30-2B3C-4D4E-9FA0-1B2C3D4E5F60', name: 'iPhone 17', runtime: 'iOS 26.2', state: 'Shutdown', family: 'phone', deviceType: 'com.apple.CoreSimulator.SimDeviceType.iPhone-17' },
    { udid: 'android:Pixel_9_API_35', name: 'Pixel 9 API 35', runtime: 'Android 15', state: 'Shutdown', family: 'phone', deviceType: 'android:pixel_9', platform: 'android' },
    { udid: '9F406152-4D5E-4F60-B1C2-3D4E5F607182', name: 'iPhone 16e', runtime: 'iOS 26.2', state: 'Shutdown', family: 'phone', deviceType: 'com.apple.CoreSimulator.SimDeviceType.iPhone-16e' },
    { udid: '8E3F5041-3C4D-4E5F-A0B1-2C3D4E5F6071', name: 'iPad Pro 13-inch (M5)', runtime: 'iOS 26.2', state: 'Shutdown', family: 'pad', deviceType: 'com.apple.CoreSimulator.SimDeviceType.iPad-Pro-13-inch-M5-16GB' },
  ];
  const axeScenario = previewScenario.get('axe');
  let axe = axeScenario !== 'missing' && axeScenario !== 'install-failed';
  let selected: string | null = null, seq = 1, dark = false;
  const inputs: unknown[] = [];
  let lastTap: { x: number; y: number } | null = null;
  const poses = new Map<string, 'closed' | 'book' | 'open'>();
  const inners: Record<string, { width: number; height: number }> = { A1B2: { width: 951, height: 669 } };
  const screens: Record<string, { width: number; height: number; scale: number; homeButton: boolean }> = { '5B7E': { width: 820, height: 1180, scale: 2, homeButton: false }, '6C1D': { width: 420, height: 912, scale: 3, homeButton: false }, '7D2E': { width: 402, height: 874, scale: 3, homeButton: false }, 'A1B2': { width: 466, height: 678, scale: 3, homeButton: false }, '8E3F': { width: 1032, height: 1376, scale: 2, homeButton: false }, '9F40': { width: 390, height: 844, scale: 3, homeButton: false }, andr: { width: 412, height: 915, scale: 2.625, homeButton: false } };
  (window as any).__simSetPose = (udid: string, pose: 'closed' | 'book' | 'open') => { poses.set(udid, pose); seq++; }; // tests: the hinge moved outside PandaCode
  const screenOf = (udid: string | null) => ({ ...(screens[udid?.slice(0, 4) ?? ''] ?? { width: 402, height: 874, scale: 3, homeButton: false }), inner: inners[udid?.slice(0, 4) ?? ''] ?? null });
  /** The display frames and taps use: the Duo's inner display when it is not closed. */
  const activeOf = (udid: string) => { const screen = screenOf(udid); return screen.inner && (poses.get(udid) ?? 'closed') !== 'closed' ? screen.inner : screen; };
  const status = () => ({ available: true, axe, axeInstall: 'brew install cameroncooke/axe/axe', android: true, devices: devices.map(d => ({ platform: 'ios', ...d })), selected, screen: selected ? screenOf(selected) : null, duoAvailable: true, pose: selected && devices.find(d => d.udid === selected)?.duo ? poses.get(selected) ?? 'closed' : null, error: null });
  const apps = ['Messages', 'Safari', 'Photos', 'Camera', 'Maps', 'Weather', 'Notes', 'Settings', 'Orbit', 'Music', 'Clock', 'Files'];
  const colors = ['#34c759', '#0a84ff', '#ff9f0a', '#636366', '#30b0c7', '#5ac8fa', '#ffd60a', '#8e8e93', '#ffd43b', '#ff375f', '#1c1c1e', '#007aff'];
  async function frame(udid: string): Promise<ArrayBuffer> {
    const { width, height } = activeOf(udid), scale = 1.5;
    const canvas = new OffscreenCanvas(width * scale, height * scale), g = canvas.getContext('2d')!;
    g.scale(scale, scale);
    const sky = g.createLinearGradient(0, 0, 0, height);
    sky.addColorStop(0, dark ? '#1b2a4a' : '#7fb2ff'); sky.addColorStop(1, dark ? '#3a1d4a' : '#ffc6a8');
    g.fillStyle = sky; g.fillRect(0, 0, width, height);
    g.fillStyle = '#fff'; g.font = '600 17px -apple-system, sans-serif'; g.fillText('9:41', 34, 34);
    apps.forEach((name, i) => {
      const col = i % 4, row = Math.floor(i / 4), x = 26 + col * ((width - 52) / 4) + 6, y = 110 + row * 100;
      g.fillStyle = colors[i]; g.beginPath(); g.roundRect(x, y, 62, 62, 14); g.fill();
      g.fillStyle = '#fff'; g.font = '500 11px -apple-system, sans-serif'; g.textAlign = 'center'; g.fillText(name, x + 31, y + 78); g.textAlign = 'start';
    });
    if (lastTap) { g.fillStyle = 'rgba(255,255,255,.55)'; g.beginPath(); g.arc(lastTap.x, lastTap.y, 18, 0, Math.PI * 2); g.fill(); }
    const image = await (await canvas.convertToBlob({ type: 'image/jpeg', quality: 0.85 })).arrayBuffer();
    const out = new Uint8Array(8 + image.byteLength);
    new DataView(out.buffer).setBigUint64(0, BigInt(seq), true);
    out.set(new Uint8Array(image), 8);
    return out.buffer;
  }
  const device = (udid: unknown) => { const found = devices.find(d => d.udid === udid); if (!found) throw new Error('That simulator is not available.'); return found; };
  return {
    inputs, status,
    installAxe() {
      if (axeScenario === 'install-failed') throw new Error('Homebrew could not install AXe.');
      axe = true;
      return status();
    },
    createDuo() {
      let duo = devices.find(d => d.duo);
      if (!duo) { duo = { udid: 'A1B2C3D4-0000-4000-8000-00000000D0D0', name: 'iPhone Duo', runtime: 'iOS 27.1', state: 'Shutdown', family: 'phone', deviceType: 'com.apple.CoreSimulator.SimDeviceType.iPhone-Duo', duo: true }; devices.push(duo); }
      selected = duo.udid; return status();
    },
    /** A real fold takes about half a second before the new display answers. */
    async pose(udid: unknown, pose: 'closed' | 'book' | 'open') {
      const found = device(udid);
      await new Promise(resolve => setTimeout(resolve, 250));
      poses.set(found.udid, pose); lastTap = null; seq++; return status();
    },
    select(udid: unknown) { if (udid != null) device(udid); selected = udid == null ? null : String(udid); return status(); },
    power(udid: unknown, on: boolean) { device(udid).state = on ? 'Booted' : 'Shutdown'; seq++; return status(); },
    async frame(udid: unknown, after: number) {
      const found = device(udid);
      if (found.state !== 'Booted') throw new Error(`${found.name} is shutdown. Boot it first.`);
      if (after >= seq) { await new Promise(resolve => setTimeout(resolve, 400)); return new ArrayBuffer(0); }
      return frame(found.udid);
    },
    input(udid: unknown, input: { kind: string; x?: number; y?: number }) {
      const found = device(udid); if (found.state !== 'Booted') throw new Error(`${found.name} is shutdown. Boot it first.`);
      inputs.push(structuredClone(input));
      if (input.kind === 'tap' && input.x != null && input.y != null) lastTap = { x: input.x, y: input.y };
      if (input.kind === 'button') lastTap = null;
      seq++; return `${input.kind} done`;
    },
    appearance(mode: unknown) { dark = mode === 'dark'; seq++; return `Appearance set to ${mode}.`; },
    async capture(udid: unknown) { return (await frame(device(udid).udid)).slice(8); },
  };
})();
/** Imported VS Code themes, as the native importer would store them. */
const previewThemes = (() => {
  const dracula = { id: 'dracula-theme.theme-dracula.dracula', name: 'Dracula', extension: 'Dracula Official', kind: 'dark', colors: { 'editor.background': '#282a36', 'editor.foreground': '#f8f8f2', 'sideBar.background': '#21222c', 'activityBar.background': '#343746', 'button.background': '#44475a', 'button.foreground': '#f8f8f2', 'focusBorder': '#bd93f9', 'list.hoverBackground': '#44475a75', 'descriptionForeground': '#6272a4', 'terminal.ansiGreen': '#50fa7b', 'terminal.ansiRed': '#ff5555', 'errorForeground': '#ff5555', 'panel.border': '#bd93f9' } };
  const tokyo = { id: 'enkia.tokyo-night.tokyo-night', name: 'Tokyo Night', extension: 'Tokyo Night', kind: 'dark', colors: { 'editor.background': '#1a1b26', 'editor.foreground': '#a9b1d6', 'sideBar.background': '#16161e', 'button.background': '#3d59a1dd', 'button.foreground': '#ffffff', 'focusBorder': '#545c7e33', 'textLink.foreground': '#7aa2f7', 'list.hoverBackground': '#13131a', 'descriptionForeground': '#515670', 'terminal.ansiGreen': '#73daca', 'terminal.ansiRed': '#f7768e' } };
  const githubLight = { id: 'github.github-vscode-theme.github-light-default', name: 'GitHub Light Default', extension: 'GitHub Theme', kind: 'light', colors: { 'editor.background': '#ffffff', 'editor.foreground': '#1f2328', 'sideBar.background': '#f6f8fa', 'button.background': '#1f883d', 'button.foreground': '#ffffff', 'focusBorder': '#0969da', 'list.hoverBackground': '#eaeef280', 'descriptionForeground': '#656d76', 'panel.border': '#d0d7de' } };
  let installed: any[] = [githubLight];
  const add = (themes: any[]) => { installed = [...installed.filter(t => !themes.some(n => n.id === t.id)), ...themes]; return structuredClone(themes); };
  return {
    list: () => structuredClone(installed),
    import(path: string) { if (!/\.vsix$/i.test(path)) throw new Error('Choose a .vsix file.'); return add([tokyo]); },
    install(id: string) {
      if (!/^[\w-]+\.[\w.-]+$/.test(id.trim())) throw new Error('Use the extension ID, such as dracula-theme.theme-dracula.');
      if (id.trim() !== 'dracula-theme.theme-dracula') throw new Error(`Open VSX has no extension ${id.trim()}.`);
      return add([dracula]);
    },
    remove(id: string) { installed = installed.filter(t => t.id !== id); },
  };
})();
/** Optional token-saver tools the preview's sample machine has; installing one flips it. */
const previewTools: Record<string, { name: string; version: string; install: string; installable: boolean; installed: boolean }> = {
  rtk: { name: 'RTK', version: '1.0.1', install: 'brew install rtk', installable: true, installed: false },
  gortex: { name: 'Gortex', version: '0.62.0', install: 'curl -fsSL https://get.gortex.dev | sh', installable: false, installed: true },
  pxpipe: { name: 'pxpipe', version: '0.16.0', install: 'npm install -g pxpipe-proxy', installable: true, installed: false },
};
const previewToolsReply = () => ({ tools: Object.entries(previewTools).map(([id, item]) => ({ id, name: item.name, installed: item.installed, version: item.installed ? item.version : '', install: item.install, installable: item.installable, path: item.installed ? `/usr/local/bin/${id}` : '' })) });
const listeners = new Map<string, Set<(event: any) => void>>();
const timers = new Map<string, number>();
const activeTools = new Map<string, { activity: ToolActivity; message: Message }>();
let browserHistory: string[] = [], browserIndex = -1;
let browserState: BrowserStatus = { url: '', title: '', loading: false, canGoBack: false, canGoForward: false, picking: false };
let browserDocumentGeneration = 0;
let browserTaskId: string | null = null;
function browserChanged(): void { browserState.canGoBack = browserIndex > 0; browserState.canGoForward = browserIndex < browserHistory.length - 1; emit('browser-state', { ...browserState }); }
function emit(name: string, event: unknown) { listeners.get(name)?.forEach(fn => fn(event)); }
/** As native `design::ipc::emit_changed`: a desktop save's `design-changed` carries `origin: "studio"` and its `kind`. */
function studioDesignChanged(args: Record<string, any>, kind: 'board' | 'system' | 'comments' | 'canvas', board?: string): void {
  emit('design-changed', { projectId: args.projectId, sessionId: args.sessionId ?? null, ...(board !== undefined ? { board } : {}), origin: 'studio', kind });
}
previewProgress.onChange = sessionId => emit('progress-changed', { sessionId });
// Tests: deliver a native event, e.g. a background refresh of the open channel.
(window as any).__previewEmit = emit;
/** Like native `computer_status().approvals/handoffs`: the payloads of the prompts and handoffs still open, kept in step
 *  with their events. `window.__previewComputerPendingSeed` (set before load, e.g. `addInitScript`) stands for native still
 *  holding them across a reload: `[{ kind: 'approval' | 'handoff', ...payload }]`, emitted at install before any listener. */
const computerOpen = new Map<string, { kind: 'approvals' | 'handoffs'; payload: unknown }>();
installPreviewComputer((name, payload) => {
  const id = (payload as { id?: unknown } | null)?.id;
  if (typeof id === 'string') {
    if (name === 'computer-approval') computerOpen.set(id, { kind: 'approvals', payload });
    else if (name === 'computer-handoff') computerOpen.set(id, { kind: 'handoffs', payload });
    else if (name === 'computer-approval-done' || name === 'computer-handoff-done') computerOpen.delete(id);
  }
  emit(name, payload);
});
for (const { kind, ...request } of (window as any).__previewComputerPendingSeed ?? []) {
  (window as any)[kind === 'handoff' ? '__previewComputerHandoff' : '__previewComputerApproval'](request);
}
function computerPending(kind: 'approvals' | 'handoffs'): unknown[] {
  return [...computerOpen.values()].filter(open => open.kind === kind).map(open => open.payload);
}
/** What the app told the native side about pre-warming and the visible thread (tests read `window.__previewHints`). */
const previewHints: {
  prewarm?: string[];
  cancelled?: number;
  prewarmRemainingMs?: number;
  prewarmRequests?: { sessionId: string; seq: number; reason?: string }[];
  lowPower?: boolean;
  prewarmCancellations?: { sessionId: string; seq: number }[];
  visible?: string | null;
  visibleGeneration?: number;
  visibleSecondary?: string | null;
  visibleExtras?: string[];
  visibleViewerId?: string | null;
} = {};
(window as any).__previewHints = previewHints;
installPandaOsHooks();
// Tests: a thread's Google Colab runtimes (colab-pip.ts); stores them and sends `colab-runtime`.
(window as any).__previewColabRuntime = (sessionId: string, runtimes: unknown[]) => previewCloud.setColabRuntimes(sessionId, runtimes);
// tests: `window.__previewInterrupted = ['session-2']` (set before load) starts those tasks Interrupted;
// `__previewSetStatus(id, status)` changes one and announces it, as the native app does.
for (const id of (window as any).__previewInterrupted ?? []) sessions = sessions.map(task => task.id === id ? { ...task, status: 'interrupted' } : task);
(window as any).__previewSetStatus = (id: string, status: Session['status']) => { sessions = sessions.map(task => task.id === id ? { ...task, status } : task); emit('sessions-changed', null); };
// Tests: how many listeners an event has now, e.g. to check a view stops listening when it should.
(window as any).__previewListenerCount = (name: string) => listeners.get(name)?.size ?? 0;
export function listen(name: string, callback: (event: any) => void): () => void { if (!listeners.has(name)) listeners.set(name, new Set()); listeners.get(name)!.add(callback); return () => listeners.get(name)?.delete(callback); }
/** What the native picker "returns" in the browser preview, so attach flows can be exercised. */
export function samplePick(kind: 'files' | 'folder'): string[] {
  return kind === 'folder' ? ['/Users/you/Projects/orbit-design'] : ['/Users/you/Pictures/dashboard-mockup.png', '/Users/you/Documents/Product brief.pdf'];
}
function agent(event: AgentEvent) { emit('agent-event', event); }
/** `MESSAGE_LIMIT` in lib.rs. */
const MESSAGE_LIMIT = 16 * 1024 * 1024;
/** tests: a live `error` event for any task, saved first like lib.rs `save_agent_activity` does: the row goes into the
 * thread (newest id) and the event carries it as `data.messageId`; `{ saved: false }` is an event the backend could
 * not save (no row, no id). A classified failure (`failure`, with `loginCommand` for a login) saves as its
 * `turn_failure` envelope (lib.rs `turn_failure_content`) and the event carries the class in its data. Returns the
 * saved id. */
(window as any).__previewError = (sessionId: string, text: string, options: { saved?: boolean; failure?: string; loginCommand?: string } = {}): number | undefined => {
  const data: Record<string, unknown> = {};
  if (options.failure) data.failure = options.failure;
  if (options.loginCommand) data.loginCommand = options.loginCommand;
  if (options.saved === false) { agent({ sessionId, kind: 'error', text, data: Object.keys(data).length ? data : undefined }); return undefined; }
  const list = (messages[sessionId] ??= []);
  id = Math.max(id, ...list.map(message => message.id)) + 1;
  const content = options.failure
    ? JSON.stringify({ type: 'turn_failure', version: 1, failure: options.failure, ...(options.loginCommand ? { loginCommand: options.loginCommand } : {}), text: text.length > 8192 ? text.slice(-8192) : text })
    : text.length > 8192 ? text.slice(-8192) : text;
  list.push({ id, sessionId, role: 'error', content, createdAt: Date.now() });
  agent({ sessionId, kind: 'error', text, data: { messageId: id, ...data } });
  return id;
};
/** tests: a failed last turn a Retry offers to run again: a prompt row, then the classified error after it
 * (`__previewFailedTurn('session-1', { failure: 'auth', loginCommand: 'muse login' })`), like
 * storage.rs `last_failed_turn` finds one. */
(window as any).__previewFailedTurn = (sessionId: string, prompt: string, text: string, options: { failure?: string; loginCommand?: string } = {}): void => {
  const list = (messages[sessionId] ??= []);
  list.push({ id: ++id, sessionId, role: 'user', content: prompt, createdAt: Date.now() });
  (window as any).__previewError(sessionId, text, options);
  const s = session(sessionId); s.status = 'interrupted'; s.updatedAt = Date.now();
  emit('sessions-changed', null);
};
/** tests: a live `subagent` event for any task (`__previewSubagent('session-1', { id, name, status, … })`). */
(window as any).__previewSubagent = (sessionId: string, data: Record<string, unknown>) => agent({ sessionId, kind: 'subagent', text: '', data: { parentId: null, prompt: '', response: '', tools: [], startedAt: now, updatedAt: Date.now(), ...data } } as unknown as AgentEvent);
function session(value: unknown): Session { const result = sessions.find(s => s.id === value); if (!result) throw new Error('Task not found'); return result; }
async function createPreviewChat(args: Record<string, any>, install = false): Promise<Session> {
  if (install && !providers.some(p => p.id === args.provider)) throw new Error('Invalid harness or model.');
  const project = { id: crypto.randomUUID(), name: 'Chat', path: `/Users/you/PandaCode Chats/chat-${crypto.randomUUID().slice(0, 8)}` };
  projects.push(project);
  const created = await invoke<Session>('create_session', {
    projectId: project.id, provider: args.provider, model: args.model, mode: install ? 'ask' : args.mode,
    ...(install ? { team: false } : {}),
  });
  return session(created.id);
}
function assertIdle(s: Session): void {
  if (s.status === 'running' || s.status === 'waiting' || timers.has(s.id)) throw new Error('Stop the agent before changing this task.');
}
function taskDetails(title: unknown, description: unknown): { title: string; taskDescription: string } {
  if (typeof title !== 'string' || !title.trim() || title.length > 200) throw new Error('Title must be 1–200 characters.');
  if (typeof description !== 'string' || new TextEncoder().encode(description).length > MESSAGE_LIMIT) throw new Error('Task details must be under 16 MiB.');
  return { title: title.trim(), taskDescription: description.trim() };
}
function taskSummary(s: Session): Session {
  let taskDescription = '', length = 0;
  for (const character of s.taskDescription ?? '') {
    if (length++ === TASK_DESCRIPTION_PREVIEW_LENGTH) break;
    taskDescription += character;
  }
  return { ...s, taskDescription };
}
for (const [sessionId, history] of Object.entries(messages)) {
  if (history.some(message => message.role === 'user') && history.some(message => message.role === 'assistant')) {
    const marker: Message = { id: ++id, sessionId, role: 'changes', content: '', createdAt: history.at(-1)!.createdAt };
    turnChanges.finish(marker); history.push(marker);
  }
}
function finishTiming(sessionId: string): void {
  const history = messages[sessionId] ?? [];
  const user = [...history].reverse().find(message => message.role === 'user');
  if (user && user.turnDurationMs == null) user.turnDurationMs = Math.max(0, Date.now() - user.createdAt);
  // The Morning brief reproduces a reference with no file changes, so it gets no changes card.
  if (!user || history.at(-1)?.role === 'changes' || sessionId === BRIEF_ID) return;
  const marker: Message = { id: ++id, sessionId, role: 'changes', content: '', createdAt: Date.now() };
  turnChanges.finish(marker); history.push(marker);
  agent({ sessionId, kind: 'turn_changes', text: '', data: { messageId: marker.id, turnChanges: marker.turnChanges } });
}
/* A task on another computer: like remote/mirror.rs, its history here is what was copied
 * from the host, which happens when a run ends (just before its `done`). */
const mirrorSynced = new Map<string, number>();
function syncMirror(sessionId: string): void { if (mirrorSynced.has(sessionId)) mirrorSynced.set(sessionId, id); }
/* tests: a long mirror thread copied newest page first; older pages land below it with lower
 * ids (`remote_backfill_base + host id` natively) and announce themselves by `mirror-messages`. */
(window as any).__previewMirrorThread = (total: number, tail: number) => {
  const sessionId = 'mirror-long', at = (i: number): Message => ({ id: 100000 + i, sessionId, role: i % 2 ? 'assistant' : 'user', content: `Message ${String(i).padStart(3, '0')}`, createdAt: now - (total - i) * 1000 });
  sessions.unshift({ ...sessions[0], id: sessionId, title: 'Long remote thread', resumeId: null, remoteDevice: { id: 'dev-studio', name: 'Studio iMac' }, lastResponseAt: now });
  messages[sessionId] = Array.from({ length: tail }, (_, k) => at(total - tail + k));
  let oldest = total - tail;
  (window as any).__previewMirrorBackfill = (count: number) => {
    const from = Math.max(0, oldest - count);
    messages[sessionId] = [...Array.from({ length: oldest - from }, (_, k) => at(from + k)), ...messages[sessionId]];
    oldest = from; emit('mirror-messages', { sessionId, older: true });
  };
  emit('sessions-changed', {});
};
/* tests: a mirror whose host runs subagents and an architect team. `list_subagents` answers
 * with what native code would have saved from the host's events; `remote_team` and
 * `remote_worker_messages` answer like remote/mirror.rs from the host's `task.team`. */
const mirrorSubagents = new Map<string, Map<string, unknown>>();
// ?unreadable: the damaged task's saved child row as storage/subagents.rs lists one whose name and status
// could not be read: placeholders plus `unreadableFields`, answered by list_subagents and get_subagent.
if (typeof location !== 'undefined' && new URLSearchParams(location.search).has('unreadable')) {
  mirrorSubagents.set('unreadable-task', new Map([['unreadable-agent', { id: 'unreadable-agent', parentId: null, name: 'Unavailable', prompt: 'Check the damaged index', status: 'unreadable', response: 'Checked the index before its snapshot was damaged.', startedAt: now - 2000, updatedAt: now - 1000, unreadableFields: ['name', 'status'] }]]));
}
const mirrorTeams = new Map<string, TeamSnapshot>();
const mirrorWorkerMessages = new Map<string, Message[]>();
(window as any).__previewMirrorTeam = (sessionId = 'mirror-team') => {
  sessions.unshift({ ...sessions[0], id: sessionId, title: 'Remote team task', resumeId: null, status: 'running', remoteDevice: { id: 'dev-studio', name: 'Studio iMac' }, lastResponseAt: now });
  messages[sessionId] = [{ id: ++id, sessionId, role: 'user', content: 'Split the docs work', createdAt: now }];
  const worker = (n: number, status: TeamWorker['status'], summary: string): TeamWorker => ({ id: `w${n}`, sessionId: `host-worker-${n}`, profileId: 'auto', name: `Worker ${n}`, provider: 'codex', model: 'gpt-5.5', status, assignment: `Part ${n}`, summary, error: null, dependsOn: [], files: [], readOnly: false, attempt: 1, abandoned: false, checkpoint: null, createdAt: now, updatedAt: now });
  mirrorTeams.set(sessionId, { sessionId, config: { auto: true, workers: [], maxParallel: 0, maxRounds: 6, maxAssignments: 0, workspace: 'shared', summaryLimit: 0 }, status: 'running', round: 1, revision: 1, workers: [worker(1, 'completed', 'Wrote the intro'), worker(2, 'running', '')], error: null, summary: null, updatedAt: now });
  // `__previewMirrorLongWorker(n)`: worker 1's transcript becomes n messages, several pages long.
  (window as any).__previewMirrorLongWorker = (count: number) => mirrorWorkerMessages.set('w1', Array.from({ length: count }, (_, index) => ({ id: index + 1, sessionId: 'host-worker-1', role: index % 2 ? 'assistant' : 'user', content: `Worker line ${index + 1}`, createdAt: now }) as Message));
  mirrorWorkerMessages.set('w1', [{ id: 1, sessionId: 'host-worker-1', role: 'user', content: 'Part 1', createdAt: now }, { id: 2, sessionId: 'host-worker-1', role: 'assistant', content: 'Intro written on the host.', createdAt: now }]);
  emit('sessions-changed', {});
  const w = window as any;
  // The host's `subagent` events, re-emitted under the local id (and saved, as natively).
  w.__mirrorSubagent = (data: { id: string }) => { mirrorSubagents.set(sessionId, new Map(mirrorSubagents.get(sessionId)).set(data.id, data)); agent({ sessionId, kind: 'subagent', text: '', data } as unknown as AgentEvent); };
  // A `team` event: the host changed a worker row.
  w.__mirrorTeamWorker = (row: Partial<TeamWorker> & { id: string }) => {
    const team = mirrorTeams.get(sessionId)!;
    const workers = team.workers.some(item => item.id === row.id) ? team.workers.map(item => item.id === row.id ? { ...item, ...row } : item) : [...team.workers, { ...team.workers[0], ...row }];
    mirrorTeams.set(sessionId, { ...team, workers, revision: team.revision + 1 });
    agent({ sessionId, kind: 'team', text: '', data: row } as unknown as AgentEvent);
  };
};
function finish(sessionId: string, content: string) { const time = Date.now(); messages[sessionId].push({ id: ++id, sessionId, role: 'assistant', content, createdAt: time }); finishTiming(sessionId); const s = session(sessionId); if (content.trim()) s.lastResponseAt = time; s.status = 'idle'; s.taskStage = 'review'; s.updatedAt = time; timers.delete(sessionId); activeTools.delete(sessionId); syncMirror(sessionId); agent({ sessionId, kind: 'done', text: '' }); }
/** Replays the Morning brief reference: five MCP tools (running, then completed), then the answer in chunks. `?replay=N` scales the pace. */
function replayBrief(s: Session): void {
  const speed = Number(new URLSearchParams(location.search).get('replay')) || 1, at = (ms: number) => ms / speed;
  const steps: [number, () => void][] = [[0, () => agent({ sessionId: s.id, kind: 'status', text: 'Working on it…' })]];
  briefTools.forEach((spec, i) => {
    const tool: ToolActivity = { id: `brief-tool-${crypto.randomUUID()}`, ...spec, status: 'running', output: '' };
    const message: Message = { id: ++id, sessionId: s.id, role: 'tool', content: encodeTool(tool), createdAt: 0 };
    const [start, end] = briefTimings.tools[i];
    steps.push([start, () => { message.createdAt = Date.now(); messages[s.id].push(message); activeTools.set(s.id, { activity: tool, message }); agent({ sessionId: s.id, kind: 'tool', text: tool.name, tool: { ...tool } }); }]);
    steps.push([end, () => { tool.status = 'completed'; tool.output = spec.output; message.content = encodeTool(tool); activeTools.delete(s.id); agent({ sessionId: s.id, kind: 'tool', text: `${tool.name} completed`, tool: { ...tool } }); }]);
  });
  for (let cursor = 0, n = 0; cursor < briefAnswer.length; cursor += briefTimings.textChunk, n++) {
    const chunk = briefAnswer.slice(cursor, cursor + briefTimings.textChunk);
    steps.push([briefTimings.textStart + n * briefTimings.textEvery, () => { s.lastResponseAt = Date.now(); agent({ sessionId: s.id, kind: 'text', text: chunk }); }]);
  }
  const last = steps[steps.length - 1][0];
  steps.push([last + 150, () => finish(s.id, briefAnswer)]);
  const run = (index: number) => {
    if (index >= steps.length) return;
    steps[index][1]();
    if (index + 1 < steps.length) timers.set(s.id, window.setTimeout(() => run(index + 1), Math.max(0, at(steps[index + 1][0] - steps[index][0]))));
  };
  timers.set(s.id, window.setTimeout(() => run(0), 0));
}
const codexPreferences: Record<string, string | boolean> = { personality: 'none', memory: false };
const previewImports = [{ id: 'preview-instructions', title: 'Project instructions', description: 'Sample project instructions from Claude Code.', source: 'Claude Code' }, { id: 'preview-skills', title: 'Project skills', description: 'Sample coding skills.', source: 'Kimi Code' }];
const importedPreviewItems = new Set<string>();
function codexTask(value: unknown): Session {
  const task = session(value); if (task.provider !== 'codex') throw new Error('Use the Codex harness for this command.'); return task;
}
function emitGoal(task: Session): void { agent({ sessionId: task.id, kind: 'goal', text: '', data: structuredClone(task.goalState ?? null) }); }
function runPreviewGoal(task: Session): void {
  window.clearTimeout(timers.get(task.id));
  task.status = 'running'; task.taskStage = 'in_progress'; task.completedAt = null;
  agent({ sessionId: task.id, kind: 'status', text: 'Working toward goal (browser preview)' });
  const text = 'This is a sample goal in the browser preview. The native app keeps Codex running across turns and reports its actual goal progress.';
  let cursor = 0;
  const turnStartedAt = Date.now();
  const tick = () => {
    if (task.goalState?.status !== 'active') return;
    if (cursor < text.length) {
      const chunk = text.slice(cursor, cursor + 16); cursor += chunk.length;
      agent({ sessionId: task.id, kind: 'text', text: chunk });
      task.lastResponseAt = Date.now();
      if (cursor >= text.length) {
        const history = (messages[task.id] ??= []);
        const marker: Message = { id: 0, sessionId: task.id, role: 'changes', content: '', createdAt: Date.now() };
        marker.turnDurationMs = Math.max(0, Date.now() - turnStartedAt);
        history.push({ id: ++id, sessionId: task.id, role: 'assistant', content: text, createdAt: Date.now() });
        marker.id = ++id; history.push(marker);
        turnChanges.finish(marker);
        agent({ sessionId: task.id, kind: 'turn_complete', text: '' });
        agent({ sessionId: task.id, kind: 'turn_changes', text: '', data: { messageId: marker.id, turnChanges: marker.turnChanges } });
      }
    }
    task.goalState.tokensUsed += 12; task.goalState.updatedAt = Math.floor(Date.now() / 1000);
    task.goalState.timeUsedSeconds = Math.max(task.goalState.timeUsedSeconds, task.goalState.updatedAt - task.goalState.createdAt);
    if (task.goalState.tokenBudget !== null && task.goalState.tokensUsed >= task.goalState.tokenBudget) {
      task.goalState.status = 'budgetLimited'; task.status = 'idle'; timers.delete(task.id); emitGoal(task); agent({ sessionId: task.id, kind: 'done', text: '' }); return;
    }
    emitGoal(task); timers.set(task.id, window.setTimeout(tick, cursor < text.length ? 35 : 1000));
  };
  timers.set(task.id, window.setTimeout(tick, 150));
}
/** Sample estimated API cost for the Agent usage window: a year of Claude Code, Codex and OpenCode days at 14:00 local. */
const sampleModels = [{ provider: 'claude', name: 'claude-opus-5-5', priced: true }, { provider: 'codex', name: 'gpt-6-astra', priced: true }, { provider: 'codex', name: 'codex-auto-review', priced: false }, { provider: 'opencode', name: 'big-pickle', priced: true }] as const;
const i2p = (model: number) => sampleModels[model]?.provider ?? 'claude';
function sampleUsageLedger() {
  const today = new Date(); let seed = 11;
  const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  const rows: [number, number, number, number, number, number, number, number][] = [];
  const sessions: { provider: string; first: number; last: number }[] = [];
  for (let back = 364; back >= 0; back--) {
    const hour = Math.floor(new Date(today.getFullYear(), today.getMonth(), today.getDate() - back, 14).getTime() / 3_600_000);
    const weekend = [0, 6].includes(new Date(hour * 3_600_000).getDay());
    sampleModels.forEach((model, index) => {
      const roll = random();
      if (roll < (weekend ? 0.6 : 0.2) || (index === 2 && roll < 0.8)) return;
      const scale = (index === 0 ? 9e6 : 4e6) * (0.2 + roll * roll * 2.5) * (back < 30 ? 1.6 : 1);
      const [input, read, write, output] = [scale * 0.004, scale * 0.93, scale * 0.04, scale * 0.026].map(Math.round);
      const cost = model.priced ? (index === 0 ? input * 4e-6 + read * 2e-7 + write * 5e-6 + output * 2e-5 : input * 1e-5 + read * 1e-6 + output * 5e-5) : 0;
      const savings = model.priced ? read * (index === 0 ? 3.8e-6 : 9e-6) : 0;
      rows.push([hour, index, input, read, write, output, cost, savings]);
      if (index < 2 || model.provider === 'opencode') sessions.push({ provider: model.provider, first: hour, last: hour });
    });
  }
  return { scannedAt: Date.now(), pricing: { source: 'bundled', fetchedAt: null }, sources: ['claude', 'codex', 'opencode'], models: sampleModels, rows, sessions };
}
/** A deterministic year of sample activity: quieter weekends, occasional gaps, today at 3,420 tokens. */
function sampleDailyTokens(): { date: string; tokens: number }[] {
  const today = new Date(); let seed = 7;
  const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  const key = (date: Date) => `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, '0')}-${String(date.getDate()).padStart(2, '0')}`;
  return Array.from({ length: 300 }, (_, i) => new Date(today.getFullYear(), today.getMonth(), today.getDate() - 299 + i)).flatMap((date, i, all) => {
    if (i === all.length - 1) return [{ date: key(date), tokens: 3420 }];
    const weekend = date.getDay() === 0 || date.getDay() === 6, roll = random();
    if (roll < (weekend ? 0.6 : 0.18)) return [];
    return [{ date: key(date), tokens: Math.round((weekend ? 900 : 2400) * (0.3 + roll * roll * 3.2)) }];
  });
}
const previewQueueHolds = new Map<string, string>();
let previewHoldSeq = 0;

/** Preview queues persist in localStorage so a reload behaves like a restart. */
/** As turn_origin: each task's last run origin (unattended or not), and the entries `queue_take` handed out by origin.
 *  A send is unattended unless `attended: true`, an entry taken attended or a `followUp` of an attended run says otherwise. */
const previewRunOrigins = new Map<string, boolean>();
const previewTakenUnattended = new Set<string>(), previewTakenAttended = new Set<string>();
const previewFollowUp = (sessionId: string, followUp: unknown) => followUp === true && (previewRunOrigins.get(sessionId) ?? true);
const previewSendUnattended = (sessionId: string, args: Record<string, unknown>) => (args.queueEntryId ? !previewTakenAttended.has(String(args.queueEntryId)) : args.followUp !== true && args.attended !== true) || previewFollowUp(sessionId, args.followUp);
type PreviewQueued = { id: string; sessionId: string; position: number; text: string; attachments: unknown[]; createdAt: number; updatedAt: number; unattended: boolean };
function previewQueue(): PreviewQueued[] {
  try { return (JSON.parse(localStorage.getItem('pandacode.preview.queue') ?? '[]') as PreviewQueued[]).filter(e => sessions.some(task => task.id === e.sessionId)).sort((a, b) => a.sessionId.localeCompare(b.sessionId) || a.position - b.position); } catch { return []; }
}
function savePreviewQueue(queue: PreviewQueued[]): void { try { localStorage.setItem('pandacode.preview.queue', JSON.stringify(queue)); } catch { /* preview only */ } }
/** Sample conversations from Claude Code, Codex and ZCode for the Import conversations window. */
const previewImportables: Record<'claude' | 'codex' | 'zcode', { id: string; title: string; folder: string; updatedAt: number; messages: number | null; model: string | null }[]> = {
  claude: [
    { id: '7d3f2c1a-0b4e-4c6d-9a8b-1f2e3d4c5b6a', title: 'Fix login redirect loop', folder: '/Users/you/Projects/orbit', updatedAt: now - 3 * 3600000, messages: 24, model: 'claude-opus-5-5' },
    { id: '1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d', title: 'Draft the pricing page copy', folder: '/Users/you/Projects/marketing-site', updatedAt: now - 2 * 86400000, messages: 12, model: 'claude-sonnet-5' },
    { id: '9f8e7d6c-5b4a-4938-8271-6a5b4c3d2e1f', title: 'Old scratch experiment', folder: '/missing/scratch', updatedAt: now - 40 * 86400000, messages: 3, model: null },
  ],
  codex: [
    { id: '4c5d6e7f-8a9b-4c0d-9e1f-2a3b4c5d6e7f', title: 'Speed up the search index', folder: '/Users/you/Projects/pandacode', updatedAt: now - 5 * 3600000, messages: null, model: 'gpt-6-astra' },
  ],
  zcode: [
    { id: 'sess_6b7c8d9e-0f1a-4b2c-8d3e-4f5a6b7c8d9e', title: 'Trace a slow build', folder: '/Users/you/Projects/demo-app', updatedAt: now - 7 * 3600000, messages: 9, model: null },
  ],
};
/** Mirrors native storage: a New task draft is published by its first saved prompt. */
function settleDraft(task: Session): Session {
  if (task.draft && (messages[task.id] ?? []).some(message => message.role === 'user' && message.content.trim())) { task.draft = false; task.createdAt = Date.now(); }
  return task;
}
function commandPanel(task: Session, request: Record<string, any>): CommandPanel {
  const notes = ['Browser preview · sample data. No harness or account operation is executed.'];
  switch (request.action) {
    case 'usage': return { kind: 'usage', accountLabel: 'Preview account', plan: 'Sample plan', windows: [{ id: 'primary', label: '5-hour limit', usedPercent: 28, resetsAt: Math.floor(Date.now() / 1000) + 7200 }, { id: 'secondary', label: 'Weekly limit', usedPercent: 41 }], stats: [{ label: 'Recorded tokens', value: '83,420' }], daily: sampleDailyTokens(), notes };
    case 'hooks': return { kind: 'hooks', items: [{ id: 'preview-hook', title: 'After editing', description: 'A sample configured lifecycle hook.', source: 'Project', enabled: true }], notes };
    case 'plugins': return { kind: 'plugins', items: [{ id: 'preview-plugin', title: 'Project docs', description: 'Sample documentation integration.', source: 'Project', status: 'Enabled' }], notes };
    case 'preferences': return { kind: 'preferences', fields: [{ id: 'personality', label: 'Response style', type: 'select', value: codexPreferences.personality, options: [{ value: 'none', label: 'Default' }, { value: 'friendly', label: 'Friendly' }, { value: 'pragmatic', label: 'Pragmatic' }] }, { id: 'memory', label: 'Memories', type: 'toggle', value: codexPreferences.memory, description: 'Sample preference for future tasks.' }], notes };
    case 'setPreference': {
      if (request.id === 'personality' && ['none', 'friendly', 'pragmatic'].includes(request.value) || request.id === 'memory' && typeof request.value === 'boolean') codexPreferences[request.id] = request.value;
      else throw new Error('Unknown or invalid Codex preference.');
      return commandPanel(task, { action: 'preferences' });
    }
    case 'imports': return { kind: 'imports', items: previewImports.filter(item => !importedPreviewItems.has(item.id)), notes };
    case 'importSelected': {
      if (!Array.isArray(request.ids) || !request.ids.length || request.ids.some((id: unknown) => !previewImports.some(item => item.id === id))) throw new Error('Select available import items.');
      request.ids.forEach((id: string) => importedPreviewItems.add(id));
      return { kind: 'result', title: 'Sample import complete', description: `${request.ids.length} selected item${request.ids.length === 1 ? '' : 's'} marked imported in this preview.`, notes };
    }
    case 'conversations': return { kind: 'conversations', mode: 'resume', items: [...sessions.filter(s => s.provider === 'codex' && s.projectId === task.projectId && s.resumeId && s.id !== task.id).map(s => ({ id: s.resumeId!, title: s.title, source: 'Codex', updatedAt: s.updatedAt })), { id: 'preview-remote-conversation', title: 'Review project architecture', description: 'Sample Codex conversation in this project.', source: 'Codex' }], cursor: null, notes };
    default: throw new Error('Unknown Codex command operation.');
  }
}
function slashCatalog(provider: ProviderId) {
  const local = [
    ['new', 'Start a new task in this project', 'new'],
    ['model', 'Choose a harness, model, and reasoning effort', 'model'],
    ['permissions', 'Choose this task’s approval behavior', 'permissions'],
    ['settings', 'Open PandaCode settings', 'settings'],
    ['theme', 'Switch appearance', 'theme'],
    ['help', 'Browse available slash commands', 'help'],
    ['skills', 'Browse harness skills', 'skills'],
    ['diff', 'Show changes in this checkout', 'diff'],
    ['status', 'Show task and context status', 'status'],
    ['context', 'Show context usage', 'status'],
    ['mcp', 'Show configured integrations', 'integrations'],
    ['resume', 'Choose a conversation to continue', provider === 'codex' ? 'conversations' : 'resume'],
    ['rename', 'Rename this task', 'rename'],
    ['btw', 'Ask on the side while this task keeps working', 'btw'],
    ['copy', 'Copy the latest agent response', 'copy'],
    ['pwd', 'Show the working directory', 'pwd'],
    ['console', 'Open the harness console', 'console'],
  ];
  const codex = [
    ['goal', 'Manage the task goal and token budget', 'goal'], ['usage', 'Inspect Codex account usage', 'usage'],
    ['hooks', 'Inspect lifecycle hooks', 'hooks'], ['import', 'Choose setup to import', 'imports'],
    ['plugins', 'Inspect installed plugins', 'plugins'], ['fork', 'Continue in a separate task', 'fork'],
    ['side', 'Continue in a separate task', 'fork'],
    ['archive', 'Archive this task', 'archive'], ['delete', 'Delete this task', 'delete'],
    ['export', 'Export this conversation', 'export'], ['worktree', 'Create a worktree task', 'worktree'],
    ['plan', 'Choose collaboration mode', 'plan'], ['fast', 'Choose service tier', 'fast'],
    ['agents', 'Browse running tasks', 'agents'], ['subagents', 'Browse child agents', 'subagents'],
    ['mention', 'Attach a workspace file', 'mention'], ['cd', 'Change working directory', 'cd'],
    ['init', 'Create project instructions', 'init'], ['recap', 'Summarize this conversation', 'recap'],
    ['personality', 'Choose response style', 'preferences'], ['experimental', 'Configure experimental features', 'preferences'],
    ['memories', 'Configure memory preferences', 'preferences'], ['ps', 'Inspect background jobs', 'jobs'],
    ['stop', 'Choose jobs to stop', 'jobs'], ['clean', 'Choose jobs to stop', 'jobs'],
  ];
  const accepts = new Set(['rename', 'btw', 'goal', 'usage', 'conversations', 'fork', 'export', 'worktree', 'plan', 'fast', 'mention', 'cd', 'init', 'recap', 'console']);
  const commands = [...local, ...(provider === 'codex' ? codex : [])].map(([name, description, action]) => ({ id: `pandacode:${name}`, name: `/${name}`, description, kind: 'action', source: 'PandaCode', action, argumentHint: accepts.has(action) ? '[arguments]' : undefined }));
  const native = provider === 'codex' ? ['review', 'compact', 'project-guide'] : provider === 'claude' ? ['compact', 'review', 'project-guide'] : ['compact', 'usage', 'tasks', 'skill:project-guide'];
  const terminal = provider === 'codex' ? ['exit', 'quit', 'keymap', 'vim', 'raw', 'title', 'statusline', 'pets', 'pet', 'clear', 'app', 'ide', 'logout', 'feedback', 'approve'] : provider === 'claude' ? ['exit', 'quit', 'login', 'logout', 'doctor'] : ["yolo", "yes", "auto", "permission", "config", "plan", "swarm", "effort", "thinking", "provider", "providers", "h", "?", "clear", "sessions", "task", "plugins", "add-dir", "experiments", "experimental", "reload", "reload-tui", "goal", "init", "fork", "title", "feedback", "undo", "editor", "logout", "disconnect", "login", "export-md", "export", "export-debug-zip", "web", "exit", "quit", "q", "version"];
  return { commands: [...commands, ...native.map(name => ({ id: `${provider}:${name}`, name: `/${name}`, description: `Sample ${provider} command`, kind: 'prompt', source: provider, action: undefined, argumentHint: '[arguments]' })), ...terminal.map(name => ({ id: `${provider}:${name}`, name: `/${name}`, description: `Open /${name} in the harness console`, kind: 'action', source: `${provider} console`, action: `console:${name}`, argumentHint: '[arguments]' }))], warnings: [] };
}
function resolveSlash(provider: ProviderId, text: string): { action: string | null; arguments: string } {
  const match = /^\/([\p{L}\p{N}_:.-]+|\?)(?:\s+([\s\S]*))?$/u.exec(text.trim());
  if (!match) return { action: null, arguments: '' };
  const command = slashCatalog(provider).commands.find(command => command.name === `/${match[1]}`);
  if (!command) throw new Error(`Unknown command /${match[1]}. Type / to browse this harness’s commands, or refresh the list.`);
  if (command.action && match[2] && !command.argumentHint) throw new Error(`${command.name} opens a PandaCode control and does not accept arguments.`);
  return { action: command.action ?? null, arguments: match[2] ?? '' };
}

// `?teams` seeds two named agent teams for the model picker.
if (typeof location !== 'undefined' && new URLSearchParams(location.search).has('teams') && !localStorage.getItem('pandacode.preview.architect-library')) {
  const team = (id: string, name: string, models: [ProviderId, string, string, string][]) => ({ id, name, updatedAt: now, setup: namedTeamSetup(name, { provider: models[0][0], harness: models[0][1], model: models[0][2], name: models[0][3] }, models.map(([provider, harness, model, label]) => ({ provider, harness, model, name: label }))) });
  localStorage.setItem('pandacode.preview.architect-library', JSON.stringify({ enabled: false, lastSetup: null, activeProfileId: null, profiles: [
    team('preview-ship-crew', 'Ship crew', [['claude', 'Claude Code', 'opus', 'Claude Opus 5'], ['codex', 'Codex', 'gpt-6-astra', 'GPT-6-Astra'], ['kimi', 'Kimi Code', 'kimi-code/k3', 'K3']]),
    team('preview-budget-trio', 'Budget trio', [['deepseek', 'DeepSeek', 'deepseek-v4-pro', 'DeepSeek V4 Pro'], ['glm', 'GLM Coding Plan', 'default', 'GLM-5.3'], ['mimo', 'MiMo Token Plan', 'default', 'MiMo-V2.6-Pro']]),
  ] }));
}
const architect = createPreviewArchitect({
  parent: session,
  assertIdle,
  append: (sessionId, role, content) => {
    const message: Message = { id: ++id, sessionId, role, content, createdAt: Date.now() };
    (messages[sessionId] ??= []).push(message);
    if (role === 'user' && content.trim()) session(sessionId).lastPromptAt = message.createdAt;
    return message;
  },
  finishTiming,
  finishChanges: user => turnChanges.finish(user),
  nextMessageId: () => ++id,
  models: provider => catalogs[provider],
  designSystem: task => {
    try { return previewDesignFor({ projectId: task.projectId, sessionId: task.id }).systemRead(); }
    catch { return undefined; }
  },
  emit: snapshot => { emit('architect-event', snapshot); emit('sessions-changed', {}); },
  agent,
});

// `?council` seeds a council partway through; `?council=passed|fixing|limit|finished|cycle|asking|accepted` shows that state.
if (typeof location !== 'undefined' && new URLSearchParams(location.search).has('council')) {
  architect.seedCouncil('session-1', new URLSearchParams(location.search).get('council') ?? '');
  // Tests score or add a seat, as a reviewer finishing would.
  (window as unknown as { __councilSeat: unknown }).__councilSeat = (seat: Parameters<typeof architect.councilSeat>[1]) => architect.councilSeat('session-1', seat);
  (window as unknown as { __councilAsk: unknown }).__councilAsk = () => architect.councilAsk('session-1');
}

const sampleDesignDoc = `# Orbit Design Philosophy

## Aesthetic Direction

Favor calm, architectural clarity with crisp hairline borders, generous spacing, and a clear hierarchy between information and actions.

## Typography and visual foundations

Pair geometric headings with tabular numerals for metrics. Design light and dark themes together using semantic color and surface tokens.

## Components and layout

Keep navigation predictable across screen widths. Give each view one primary action and keep keyboard focus visible on every interactive component.
`;
// `?designMode` seeds Design Mode in the named stage: philosophy|exploring|refining|implementing|complete|accepted.
if (typeof location !== 'undefined') {
  const params = new URLSearchParams(location.search);
  if (params.has('designMode')) {
    const seeded = architect.seedDesignMode('session-1', params.get('designMode') ?? '');
    if (seeded.designStatus?.hasDesignDoc) {
      previewDesignFor({ projectId: 'project-1', sessionId: 'session-1' }).setDesignDoc(sampleDesignDoc);
    }
  }
  (window as unknown as { __designModeSeed: unknown }).__designModeSeed = (preset: string, sessionId = 'session-1') => {
    const seeded = architect.seedDesignMode(sessionId, preset);
    const task = sessions.find(item => item.id === sessionId);
    if (task && seeded.designStatus?.hasDesignDoc) {
      const design = previewDesignFor({ projectId: task.projectId, sessionId: task.id });
      if (!design.systemRead().hasDesignDoc) design.setDesignDoc(sampleDesignDoc);
    }
    return seeded;
  };
  (window as unknown as { __setDesignDoc: unknown }).__setDesignDoc = (
    content: string | null,
    options?: { valid?: boolean; unverified?: boolean; warning?: string },
    route: PreviewDesignRoute = { projectId: 'project-1', sessionId: 'session-1' },
  ) => {
    previewDesignFor(route).setDesignDoc(content, options);
    emit('design-changed', { projectId: route.projectId, sessionId: route.sessionId ?? null, kind: 'system' });
  };
}

/* Threads an agent launched on other machines (docs/machine-orchestration.md): ordinary mirror
 * sessions here, each recorded with its parent. Tests add them with `__machineChild`. */
const machineParents = new Map<string, string>(), machineStopped = new Set<string>(), machineOffline = new Set<string>();
/** Like the native command: every live thread (running/waiting) plus the 24 newest settled ones, oldest first. */
const SETTLED_SHOWN = 24;
function machineRows(parentId: string) {
  return [...machineParents].filter(([, parent]) => parent === parentId).map(([id]) => session(id)).map(child => ({
    sessionId: child.id, title: child.title, provider: child.provider, model: child.model,
    status: machineStopped.has(child.id) && child.status === 'idle' ? 'interrupted' : child.status,
    machine: child.remoteDevice ?? { id: 'dev-studio', name: 'Studio iMac' }, createdAt: child.createdAt,
    ...(machineOffline.has(child.id) ? { hostOffline: true } : {}),
  }));
}
function machineChildren(parentId: string) {
  const all = machineRows(parentId);
  const live = (status: string) => status === 'running' || status === 'waiting';
  const settled = all.filter(child => !live(child.status)).sort((a, b) => b.createdAt - a.createdAt).slice(0, SETTLED_SHOWN);
  return [...all.filter(child => live(child.status)), ...settled].sort((a, b) => a.createdAt - b.createdAt);
}
function installMachineChildren(): void {
  const w = window as any;
  // `launch` also records the parent's pandacode_machine_launch call, as the native tool does.
  w.__machineChild ??= (parentId: string, child: { title: string; provider?: ProviderId; status?: string; machine?: { id: string; name: string }; launch?: boolean }) => {
    const parent = session(parentId), at = Date.now() + machineParents.size;
    const created = { ...parent, id: crypto.randomUUID(), title: child.title, provider: child.provider ?? 'claude', model: '', status: child.status ?? 'running', remoteDevice: child.machine ?? { id: 'dev-studio', name: 'Studio iMac' }, pinned: false, sidebarOrder: null, resumeId: null, createdAt: at, updatedAt: at, lastResponseAt: null } as Session;
    sessions.unshift(created); messages[created.id] = []; machineParents.set(created.id, parentId);
    if (child.launch) (messages[parentId] ??= []).push({ id: ++id, sessionId: parentId, role: 'tool', createdAt: at, content: encodeTool({ id: `launch-${created.id}`, name: 'pandacode_machine_launch', status: 'completed', input: JSON.stringify({ machine: created.remoteDevice!.name, prompt: child.title, provider: created.provider, model: 'default', title: child.title }), output: JSON.stringify({ thread: created.id, machine: created.remoteDevice, mode: 'ask', status: 'starting' }) }) });
    emit('sessions-changed', {});
    return created.id;
  };
  // A saved tool call or app-origin turn on a task, for transcript labels.
  w.__machineToolMessage ??= (sessionId: string, name: string, input: unknown, output: unknown) => { (messages[sessionId] ??= []).push({ id: ++id, sessionId, role: 'tool', createdAt: Date.now(), content: encodeTool({ id: `tool-${id}`, name, status: 'completed', input: JSON.stringify(input), output: JSON.stringify(output) }) }); };
  w.__machineWake ??= (sessionId: string) => {
    const at = Date.now();
    (messages[sessionId] ??= []).push({ id: ++id, sessionId, role: 'coordination', coordinationKind: 'machine_threads', content: 'Machine threads finished', createdAt: at }, { id: ++id, sessionId, role: 'assistant', content: 'Both threads finished; here is the combined report.', createdAt: at + 1 });
  };
  // The computer running a thread dropping off or coming back.
  w.__machineChildOffline ??= (id: string, offline: boolean) => { if (offline) machineOffline.add(id); else machineOffline.delete(id); emit('sessions-changed', {}); };
  w.__machineChildStatus ??= (id: string, status: string) => { session(id).status = status; agent({ sessionId: id, kind: 'status', text: status }); emit('sessions-changed', {}); };
}
/** Menu bar popover data; `window.__trayCalls` records what it asked for. */
function trayCommand(command: string, args: Record<string, any>): unknown {
  ((window as any).__trayCalls ??= []).push({ command, args });
  // `tray_listener_ready` (and any other tray_ command) is a no-op here: the preview queues no tray selections.
  if (command !== 'tray_snapshot') return undefined;
  const project = (id: string, fallback: string) => projectTitle(projects.find(project => project.id === id && project.displayName)) || fallback;
  const now = Date.now(), minutes = (m: number) => now - m * 60_000, hours = (h: number) => new Date(now + h * 3_600_000).toISOString();
  return {
    running: [
      { id: 'tray-running-1', title: 'Polish the new onboarding flow and keyboard navigation', project: project('project-2', 'PandaCode'), provider: 'claude', at: minutes(4) },
      { id: 'tray-running-2', title: 'Build search indexing', project: project('project-1', 'website'), provider: 'codex', at: minutes(27) },
    ],
    waiting: [{ id: 'tray-waiting', title: 'Run the database migration', project: 'api', provider: 'opencode', at: minutes(12) }],
    finished: [
      { id: 'tray-done', title: 'Review the API changes', project: 'api', provider: 'kimi', at: minutes(8) },
      { id: 'tray-failed', title: 'Fix flaky login test', project: project('project-2', 'PandaCode'), provider: 'codex', at: minutes(65), failed: true },
    ],
    usage: [
      { provider: 'claude', status: 'ready', plan: 'Max', stale: false, checkedAt: now, windows: [{ label: '5 hours', usedPercent: 42, resetsAt: hours(2.17) }, { label: 'Weekly', usedPercent: 83, resetsAt: hours(70) }] },
      { provider: 'codex', status: 'ready', plan: 'Pro', stale: false, checkedAt: now, windows: [{ label: '5 hours', usedPercent: 97, resetsAt: hours(0.6) }] },
      ...((window as any).__trayExtraUsage ?? []),
    ],
    checking: false,
    askingClaude: Boolean((window as any).__trayAskingClaude),
  };
}
/** The Running agents widget's commands (header and pinned window). */
/** Settings → Notifications: the native banner is a no-op in the browser preview; specs read
 * the banner arguments from __notificationsShow. */
function previewNotifications<T>(command: string, args: Record<string, any>): T {
  if (command === 'notifications_show') {
    ((window as any).__notificationsShow ??= []).push(args);
    return undefined as T;
  }
  throw new Error(`Unknown notifications command: ${command}`);
}
function previewAgentsDock<T>(command: string, args: Record<string, any>): T {
  if (command === 'agents_dock_snapshot') {
    // Tests push a native change event with this, as the app does when a run's state changes.
    (window as any).__agentsDockPush = () => emit('agents-dock-changed', structuredClone(previewAgentsDockSnapshot));
    return structuredClone(previewAgentsDockSnapshot) as T;
  }
  if (command === 'agents_dock_preferences') return structuredClone(previewAgentsDockPreferences) as T;
  if (command === 'agents_dock_save_preferences') {
    previewAgentsDockPreferences = {
      enabled: Boolean(args.enabled),
      keepOnScreen: Boolean(args.keepOnScreen),
      pinned: args.enabled ? previewAgentsDockPreferences.pinned : false,
    };
    localStorage.setItem(AGENTS_DOCK_KEY, JSON.stringify(previewAgentsDockPreferences));
    emit('agents-dock-preferences-changed', structuredClone(previewAgentsDockPreferences));
    return structuredClone(previewAgentsDockPreferences) as T;
  }
  if (command === 'agents_dock_pin') {
    if (!previewAgentsDockPreferences.enabled) throw new Error('Enable the Running agents widget first.');
    previewAgentsDockPreferences = { ...previewAgentsDockPreferences, pinned: true };
    emit('agents-dock-preferences-changed', structuredClone(previewAgentsDockPreferences));
    return null as T;
  }
  if (command === 'agents_dock_unpin') {
    previewAgentsDockPreferences = { ...previewAgentsDockPreferences, pinned: false };
    emit('agents-dock-preferences-changed', structuredClone(previewAgentsDockPreferences));
    return null as T;
  }
  if (command === 'agents_dock_set_expanded') { (window as any).__agentsDockExpanded = Boolean(args.expanded); return null as T; }
  if (command === 'agents_dock_open_task') {
    (window as any).__agentsDockOpened = args.sessionId;
    emit('overlay-open-task', { sessionId: args.sessionId });
    return null as T;
  }
  throw new Error(`Unknown running-agents command: ${command}`);
}

// Voice preview is entirely synthetic: no microphone, credentials or network traffic.
const voiceScenario = new URLSearchParams(location.search).get('voice');
const voiceLocalScenario = voiceScenario?.startsWith('local-') ? voiceScenario : null;
const voiceConfig: VoiceConfiguration = { selectedProfileId: voiceScenario && !voiceLocalScenario ? 'voice-preview' : null,
  profiles: voiceScenario && voiceScenario !== 'local-unsupported-new' ? [{ id: 'voice-preview', name: 'Local speech', provider: 'custom', endpoint: 'http://127.0.0.1:8080/inference', model: 'whisper-1', language: null, hasKey: false }] : [],
  limits: { maxSeconds: 120, maxAudioBytes: 16 * 1024 * 1024 } };
if (voiceScenario === 'missing-key') Object.assign(voiceConfig.profiles[0], {
  name: 'OpenAI speech', provider: 'openai', endpoint: 'https://api.openai.com/v1/audio/transcriptions', model: 'gpt-transcribe',
});
if (voiceScenario === 'disclosure-profile') Object.assign(voiceConfig.profiles[0], {
  name: 'Long destination fixture', model: `speech-${'m'.repeat(900)}`,
});
if (voiceScenario === 'long-profile') Object.assign(voiceConfig.profiles[0], {
  name: `Speech ${'x'.repeat(90)}`, model: `speech-${'m'.repeat(137)}`,
  endpoint: `http://127.0.0.1:8080/${'route-'.repeat(55)}`,
});
let voiceSequence = 0;
const voiceCaptures = new Map<string, { requestId: string; started: number; timer: number; cancelled: boolean; profile: VoiceConfiguration['profiles'][number]; closedText?: string }>();
const voiceCancelledRequests = new Set<string>();
const voicePendingStarts = new Map<string, { cancelled: boolean; stage: string }>();
const voiceStartGates = new Map<string, () => void>();
// Stage barriers let tests hold permission, device startup, or an already-created Start reply.
(window as any).__voiceStartRelease = (requestId: string) => voiceStartGates.get(requestId)?.();
(window as any).__voiceState = () => ({
  held: [...voiceStartGates.keys()],
  pending: [...voicePendingStarts].map(([requestId, state]) => ({ requestId, ...state })),
  active: [...voiceCaptures].map(([captureId, c]) => ({ captureId, requestId: c.requestId, recording: Boolean(c.timer), model: c.profile.model, endpoint: c.profile.endpoint, hasKey: c.profile.hasKey })),
});
// Tests: the window closes while recording. Like native, the recording stops ("transcribing", unless
// `transcribing: false`), its transcript is emitted as `voice://transcript`, and a later voice_stop returns the same text.
(window as any).__voiceSimulateWindowClose = ({ text = 'Closed window speech.', transcribing = true }: { text?: string; transcribing?: boolean } = {}) => {
  const entry = [...voiceCaptures].find(([, capture]) => capture.timer && !capture.cancelled);
  if (!entry) return null;
  const [captureId, capture] = entry;
  clearInterval(capture.timer); capture.timer = 0; capture.closedText = text;
  if (transcribing) emit('voice-event', { captureId, requestId: capture.requestId, phase: 'transcribing', elapsedMs: Date.now() - capture.started, level: 0 });
  window.setTimeout(() => emit('voice://transcript', { captureId, requestId: capture.requestId, text }), 60);
  return { captureId, requestId: capture.requestId };
};
async function voiceStartBarrier(requestId: string, stage: string): Promise<void> {
  const w = window as any;
  const hold = w.__voiceStartHold ?? (voiceScenario === 'start-delayed' ? 'permission' : null);
  if (hold !== stage) return;
  // One-shot so an immediate second attempt can start while the first reply remains held.
  w.__voiceStartHold = false;
  const pending = voicePendingStarts.get(requestId);
  if (pending) pending.stage = stage;
  await new Promise<void>(resolve => voiceStartGates.set(requestId, resolve));
  voiceStartGates.delete(requestId);
}

// Built-in local models: a fixture catalog, a timed fake download, and silent microphone tests. Nothing is fetched or recorded.
// Every fixture model is a real entry of the vendored catalog (`tests/voice-local-settings.spec.ts` checks it); only state differs.
const realVoiceModels = realVoiceCatalog.models as unknown as Omit<VoiceLocalModel, 'state' | 'active'>[];
const voiceLocalModel = (id: string, flags: Partial<VoiceLocalModel> = {}): VoiceLocalModel => {
  const real = realVoiceModels.find(model => model.id === `handy-computer/${id}`);
  if (!real) throw new Error(`Preview speech model ${id} is not in the catalog.`);
  return { ...structuredClone(real), state: 'downloadable', active: false, ...flags };
};
// `local-fresh`: nothing downloaded yet (no VAD either); `local-partial`: Canary has a resumable 40% part.
// `local-unsupported`: the computer can't run local models and a speech service is saved; `local-unsupported-new`: none is.
const voiceLocalFresh = voiceLocalScenario === 'local-fresh';
const voiceLocalUnsupported = voiceLocalScenario?.startsWith('local-unsupported') ?? false;
const voiceLocalCatalog: VoiceLocalCatalog = { vad: { state: voiceLocalFresh ? 'downloadable' : 'installed', size: realVoiceCatalog.vad.size },
  platformSupported: !voiceLocalUnsupported, defaultModel: realVoiceCatalog.defaultModel, models: [
  voiceLocalModel('parakeet-unified-en-0.6b-gguf', { state: 'installed', active: true }),
  voiceLocalModel('parakeet-tdt-0.6b-v3-gguf'),
  voiceLocalModel('whisper-tiny-gguf', { state: 'installed' }),
  voiceLocalModel('canary-180m-flash-gguf'),
  voiceLocalModel('nemotron-3.5-asr-streaming-0.6b-gguf'),
  // Voxtral Small 24B: accuracy was benchmarked but speed was not (secondsPer30s null).
  voiceLocalModel('Voxtral-Small-24B-2507-gguf'),
] };
if (voiceLocalUnsupported) voiceLocalCatalog.unsupportedReason = 'This computer’s processor lacks the instructions the speech engine needs.';
if (voiceLocalFresh) voiceLocalCatalog.models.forEach(model => Object.assign(model, { state: 'downloadable', active: false }));
// `local-unselected`: models downloaded but none selected (the selected one was deleted elsewhere).
if (voiceLocalScenario === 'local-unselected') voiceLocalCatalog.models.forEach(model => { model.active = false; });
if (voiceLocalScenario === 'local-partial') { const canary = voiceLocalModelById('canary-180m-flash-gguf'); canary.downloaded = canary.size * 0.4; }
function voiceLocalModelById(id: string): VoiceLocalModel { return voiceLocalCatalog.models.find(model => model.id === `handy-computer/${id}`)!; }
const voicePreferences: VoicePreferences = {
  destination: voiceLocalUnsupported ? 'off' : voiceLocalScenario ? 'local' : voiceScenario ? { profileId: 'voice-preview' } : 'off',
  deviceName: 'Wireless Headset', shortcutMode: 'auto', language: 'auto', unloadAfter: 'min_5', selectedModel: voiceLocalFresh || voiceLocalScenario === 'local-unselected' ? null : voiceLocalCatalog.models[0].id,
};
const VOICE_MIC_DEVICES: VoiceMicDevice[] = [{ id: 'builtin', name: 'MacBook Pro Microphone', isDefault: true }, { id: 'usb', name: 'Studio USB Mic', isDefault: false }];
const voiceDownloads = new Map<string, number>();
/** Like native, `voice_local_download` settles only when the model is installed, fails or is cancelled. */
const voiceDownloadWaiters = new Map<string, { resolve: (value: null) => void; reject: (error: Error) => void }>();
function voiceDownloadSettle(modelId: string, error?: string): void {
  const waiter = voiceDownloadWaiters.get(modelId);
  voiceDownloadWaiters.delete(modelId);
  if (error) waiter?.reject(new Error(error)); else waiter?.resolve(null);
}
const voiceLocalTest = { modelId: null as string | null, mic: false };
/** `__voiceLocalStopHold` keeps the next model test Stop transcribing until `__voiceLocalStopRelease()` or a cancel. */
let voiceLocalStopWaiter: { resolve: () => void; reject: (error: Error) => void } | null = null;
(window as any).__voiceLocalStopRelease = () => { const waiter = voiceLocalStopWaiter; voiceLocalStopWaiter = null; waiter?.resolve(); };
/** `__voiceLocalStartHold` holds the next model or microphone test start (like a slow native start) until
 * `__voiceLocalStartRelease()`, so specs can press Stop or leave Settings while it is pending. Like native, a Stop or
 * Cancel of that kind while it is held aborts it: the start rejects with VOICE_CANCELLED and a Stop resolves
 * `{ cancelled: true }`. `__voiceLocalStopCancelled` makes the next Stop answer that shape. */
type VoiceLocalStartKind = 'model' | 'mic';
const voiceLocalStartGates: { kind: VoiceLocalStartKind; resolve: () => void; reject: (error: Error) => void }[] = [];
(window as any).__voiceLocalStartRelease = () => voiceLocalStartGates.splice(0).forEach(gate => gate.resolve());
function voiceLocalStartGate(kind: VoiceLocalStartKind): Promise<void> | null {
  const w = window as any;
  if (!w.__voiceLocalStartHold) return null;
  w.__voiceLocalStartHold = false;
  return new Promise((resolve, reject) => voiceLocalStartGates.push({ kind, resolve, reject }));
}
/** Aborts a held start of `kind`; true when there was one. */
function voiceLocalAbortStart(kind: VoiceLocalStartKind): boolean {
  const held = voiceLocalStartGates.filter(gate => gate.kind === kind);
  held.forEach(gate => { voiceLocalStartGates.splice(voiceLocalStartGates.indexOf(gate), 1); gate.reject(new Error(VOICE_CANCELLED)); });
  return held.length > 0;
}
function voiceLocalStopCancelled(): boolean {
  const w = window as any;
  if (!w.__voiceLocalStopCancelled) return false;
  w.__voiceLocalStopCancelled = false;
  return true;
}
/** The local model each unfinished dictation was routed to (starting, recording, transcribing or awaiting Retry), by request. */
const voiceLocalRoutes = new Map<string, string>();
function voiceLocalRouted(modelId: string): boolean {
  const live = new Set([...voicePendingStarts.keys(), ...[...voiceCaptures.values()].filter(c => !c.cancelled).map(c => c.requestId)]);
  return [...voiceLocalRoutes].some(([requestId, model]) => model === modelId && live.has(requestId));
}
const voicePreferencePatches: Partial<VoicePreferences>[] = [];
(window as any).__voiceLocalState = () => ({
  models: voiceLocalCatalog.models.map(({ id, state, downloaded, active }) => ({ id, state, downloaded: downloaded ?? 0, active })),
  vad: structuredClone(voiceLocalCatalog.vad), preferences: structuredClone(voicePreferences), downloads: [...voiceDownloads.keys()], testing: voiceLocalTest.modelId, micTesting: voiceLocalTest.mic, preferencePatches: structuredClone(voicePreferencePatches),
});
(window as any).__voiceLocalCatalog = () => structuredClone(voiceLocalCatalog);
(window as any).__voiceInvoke = invoke;
function voiceLocalFind(modelId: unknown): VoiceLocalModel {
  const model = voiceLocalCatalog.models.find(item => item.id === modelId);
  if (!model) throw new Error('Unknown speech model.');
  return model;
}
function voiceLocalEmit(model: VoiceLocalModel, error?: string): void {
  emit('voice://local-model', { modelId: model.id, state: model.state, downloaded: model.downloaded ?? 0, size: model.size, ...(error ? { error } : {}) });
}
function voiceLocalFail(model: VoiceLocalModel, error: string): void {
  window.clearInterval(voiceDownloads.get(model.id)); voiceDownloads.delete(model.id);
  Object.assign(model, { state: 'downloadable', downloaded: 0 }); voiceLocalEmit(model, error);
  voiceDownloadSettle(model.id, error);
}
/** Ten steps of progress every 120 ms (paused while `__voiceLocalHold`), a 300 ms verify step, then installed or a scenario failure. */
function voiceLocalTick(model: VoiceLocalModel): void {
  if ((window as any).__voiceLocalHold || model.state !== 'downloading') return;
  model.downloaded = Math.min(model.size, (model.downloaded ?? 0) + model.size / 10);
  if (voiceLocalScenario === 'local-disk-full' && model.downloaded >= model.size * 0.5) { voiceLocalFail(model, 'Not enough disk space to download this model. Free some space and try again.'); return; }
  if (model.downloaded < model.size) { voiceLocalEmit(model); return; }
  window.clearInterval(voiceDownloads.get(model.id)); voiceDownloads.delete(model.id);
  model.state = 'verifying'; voiceLocalEmit(model);
  window.setTimeout(() => voiceLocalVerify(model), 300);
}
/** Finishes verification; `__voiceLocalHoldVerify` keeps a model in Verifying until cleared. */
function voiceLocalVerify(model: VoiceLocalModel): void {
  if (model.state !== 'verifying') return;
  if ((window as any).__voiceLocalHoldVerify) { window.setTimeout(() => voiceLocalVerify(model), 100); return; }
  if (voiceLocalScenario === 'local-verify-failed') { voiceLocalFail(model, 'The download did not match its checksum and was removed. Try again.'); return; }
  model.state = 'installed';
  // Like native: the first download (nothing usable selected) becomes the selected model before the call resolves.
  const selected = voiceLocalCatalog.models.find(item => item.id === voicePreferences.selectedModel && item.state === 'installed');
  if (!selected) { voiceLocalCatalog.models.forEach(item => { item.active = item.id === model.id; }); voicePreferences.selectedModel = model.id; }
  voiceLocalEmit(model);
  voiceLocalVadStep(() => voiceDownloadSettle(model.id));
}
/** The Silero VAD follows the model; it is reported through `catalog.vad`, never as the model's state. */
function voiceLocalVadStep(done: () => void): void {
  const vad = voiceLocalCatalog.vad;
  if (vad.state === 'installed') { done(); return; }
  Object.assign(vad, { state: 'downloading', downloaded: 0 });
  window.setTimeout(() => { Object.assign(vad, { state: 'installed', downloaded: vad.size }); done(); }, 150);
}
function voiceSilentWav(ms = 1000, rate = 16000): string {
  const samples = Math.round(rate * ms / 1000), view = new DataView(new ArrayBuffer(44 + samples * 2));
  const text = (offset: number, value: string) => [...value].forEach((char, i) => view.setUint8(offset + i, char.charCodeAt(0)));
  text(0, 'RIFF'); view.setUint32(4, 36 + samples * 2, true); text(8, 'WAVEfmt '); view.setUint32(16, 16, true);
  view.setUint16(20, 1, true); view.setUint16(22, 1, true); view.setUint32(24, rate, true); view.setUint32(28, rate * 2, true);
  view.setUint16(32, 2, true); view.setUint16(34, 16, true); text(36, 'data'); view.setUint32(40, samples * 2, true);
  return btoa(String.fromCharCode(...new Uint8Array(view.buffer)));
}
function voiceLocalModelCommand(command: string, args: Record<string, any>): unknown {
  if (command === 'voice_local_test_model') return voiceLocalTestCommand(args.action, args.modelId);
  const model = voiceLocalFind(args.modelId);
  if (command === 'voice_local_download') {
    if (!voiceLocalCatalog.platformSupported) throw new Error('Local speech models are not supported on this computer.');
    if (voiceDownloads.size) throw new Error('Another model is downloading. Wait for it or cancel it first.');
    if (model.state !== 'downloadable') return null;
    Object.assign(model, { state: 'downloading', downloaded: model.downloaded ?? 0 }); voiceLocalEmit(model);
    voiceDownloads.set(model.id, window.setInterval(() => voiceLocalTick(model), 120));
    return new Promise((resolve, reject) => voiceDownloadWaiters.set(model.id, { resolve, reject }));
  }
  if (command === 'voice_local_cancel_download') {
    window.clearInterval(voiceDownloads.get(model.id)); voiceDownloads.delete(model.id);
    // `__voiceLocalCancelTooLate`: the download finishes (verifies and installs) before the cancel lands, which then
    // has nothing to cancel, like native.
    if ((window as any).__voiceLocalCancelTooLate && model.state === 'downloading') {
      (window as any).__voiceLocalCancelTooLate = false;
      Object.assign(model, { state: 'verifying', downloaded: model.size }); voiceLocalEmit(model); voiceLocalVerify(model);
    }
    if (model.state === 'installed') return null;
    // Native keeps the partial file so a later download resumes.
    model.state = 'downloadable'; voiceLocalEmit(model); voiceDownloadSettle(model.id, 'Download cancelled.');
    return null;
  }
  if (command === 'voice_local_delete') {
    // Native refuses while the model downloads or an unfinished dictation is routed to it.
    if (voiceDownloads.has(model.id) || model.state === 'downloading' || model.state === 'verifying') throw new Error("Cancel this model's download before deleting it.");
    if (voiceLocalRouted(model.id)) throw new Error('A dictation is using this model. Delete it after the dictation finishes or is discarded.');
    if (voiceLocalTest.modelId === model.id) throw new Error('Stop the model test first.');
    Object.assign(model, { state: 'downloadable', downloaded: 0, active: false });
    if (voicePreferences.selectedModel === model.id) voicePreferences.selectedModel = null;
    return null;
  }
  if (command === 'voice_local_select') {
    if (model.state !== 'installed') throw new Error('Download this model before selecting it.');
    voiceLocalCatalog.models.forEach(item => { item.active = item.id === model.id; });
    voicePreferences.selectedModel = model.id;
    return structuredClone(voicePreferences);
  }
  throw new Error(`Unknown voice command: ${command}`);
}
/** `voice_local_test_model({ action, modelId })` tests the card's installed model (start names it), as native does. */
function voiceLocalTestCommand(action: unknown, modelId: unknown): unknown {
  if (action === 'start') {
    const model = voiceLocalCatalog.models.find(item => item.id === modelId);
    if (!model) throw new Error('Unknown speech model.');
    if (model.state !== 'installed') throw new Error('Download this model before testing it.');
    const gate = voiceLocalStartGate('model');
    if (gate) return gate.then(() => { voiceLocalTest.modelId = model.id; return null; });
    voiceLocalTest.modelId = model.id; return null;
  }
  if (action === 'cancel') {
    voiceLocalAbortStart('model'); voiceLocalTest.modelId = null;
    // Like native, a cancel also ends an in-flight test transcription, whose Stop rejects as cancelled.
    voiceLocalStopWaiter?.reject(new Error(VOICE_CANCELLED)); voiceLocalStopWaiter = null;
    return { text: '' };
  }
  if (voiceLocalAbortStart('model') || voiceLocalStopCancelled()) { voiceLocalTest.modelId = null; return { text: '', cancelled: true }; }
  if (!voiceLocalTest.modelId) throw new Error('No model test is recording.');
  const result = () => ({ text: (window as any).__voiceLocalText ?? 'Testing local speech on this device.' });
  if ((window as any).__voiceLocalStopHold) {
    // Transcribing: the model stays under test (and undeletable) until released or cancelled.
    (window as any).__voiceLocalStopHold = false;
    return new Promise((resolve, reject) => {
      voiceLocalStopWaiter = { resolve: () => { voiceLocalTest.modelId = null; resolve(result()); }, reject: error => { voiceLocalTest.modelId = null; reject(error); } };
    });
  }
  voiceLocalTest.modelId = null;
  return result();
}
// Like native's `voice://mic-test-level`: a synthetic 0..1 input level at ~15 Hz while the mic test records.
// Tests set `__voiceMicLevelManual` to drive the levels themselves through `__previewEmit`.
let micLevelTimer: number | undefined;
function startMicLevels(): void {
  stopMicLevels();
  if ((window as any).__voiceMicLevelManual) return;
  const started = performance.now();
  micLevelTimer = window.setInterval(() => {
    const t = (performance.now() - started) / 1000;
    emit('voice://mic-test-level', { level: t < 0.4 ? 0 : Math.min(1, 0.35 + 0.3 * Math.abs(Math.sin(t * 3.1))) });
  }, 66);
}
function stopMicLevels(): void { if (micLevelTimer !== undefined) window.clearInterval(micLevelTimer); micLevelTimer = undefined; }
/** Like native when closing the window stops a Settings test: ends the mic or model test (a held start too) and
 * emits `voice://test-ended` `{ kind, reason: 'closed' }`. */
(window as any).__voiceSimulateTestEnded = (kind: VoiceLocalStartKind) => {
  if (kind === 'mic') { voiceLocalAbortStart('mic'); voiceLocalTest.mic = false; stopMicLevels(); }
  else { voiceLocalAbortStart('model'); voiceLocalTest.modelId = null; voiceLocalStopWaiter?.reject(new Error(VOICE_CANCELLED)); voiceLocalStopWaiter = null; }
  emit('voice://test-ended', { kind, reason: 'closed' });
};

function previewVoiceLocal(command: string, args: Record<string, any>): unknown {
  if (command === 'voice_local_catalog') return structuredClone(voiceLocalCatalog);
  if (command === 'voice_preferences') {
    // `__voicePreferencesHold` holds the next reply, carrying the preferences as they were when it was asked, until
    // `__voicePreferencesRelease()` (a slow reload racing a later save).
    const snapshot = structuredClone(voicePreferences), w = window as any;
    if (!w.__voicePreferencesHold) return snapshot;
    w.__voicePreferencesHold = false;
    return new Promise(resolve => { w.__voicePreferencesRelease = () => { w.__voicePreferencesRelease = undefined; resolve(snapshot); }; });
  }
  // Like native: a partial camelCase patch merged into the stored preferences, which it returns. Every patch is
  // recorded so tests can check that Settings sends only the fields that changed.
  if (command === 'voice_update_preferences') {
    const patch = structuredClone((args.patch ?? {}) as Partial<VoicePreferences>);
    voicePreferencePatches.push(structuredClone(patch));
    Object.assign(voicePreferences, patch);
    const destination = voicePreferences.destination;
    voiceConfig.selectedProfileId = typeof destination === 'object' ? destination.profileId : null;
    return structuredClone(voicePreferences);
  }
  if (command === 'voice_mic_devices') return structuredClone(VOICE_MIC_DEVICES);
  if (command === 'voice_mic_test_start') {
    const gate = voiceLocalStartGate('mic');
    if (gate) return gate.then(() => { voiceLocalTest.mic = true; startMicLevels(); return null; });
    voiceLocalTest.mic = true; startMicLevels(); return null;
  }
  if (command === 'voice_mic_test_cancel') { voiceLocalAbortStart('mic'); voiceLocalTest.mic = false; stopMicLevels(); return null; }
  if (command === 'voice_mic_test_stop') {
    stopMicLevels();
    if (voiceLocalAbortStart('mic') || voiceLocalStopCancelled()) { voiceLocalTest.mic = false; return { wavBase64: '', durationMs: 0, cancelled: true }; }
    if (!voiceLocalTest.mic) throw new Error('No microphone test is recording.');
    voiceLocalTest.mic = false; return { wavBase64: voiceSilentWav(), durationMs: 1000 };
  }
  return voiceLocalModelCommand(command, args);
}

async function previewVoice(command: string, args: Record<string, any>): Promise<unknown> {
  const w = window as any;
  // Deliberately exclude key values from the observable call log.
  (w.__voiceCalls ??= []).push({ command, ...Object.fromEntries(Object.entries(args).filter(([key]) => key !== 'input')) });
  if (w.__voiceFailCommands?.[command] > 0) {
    w.__voiceFailCommands[command]--;
    throw new Error('Speech configuration is temporarily unavailable. Try again.');
  }
  if (/^voice_(local_|mic_|preferences$|update_preferences$)/.test(command)) return previewVoiceLocal(command, args);
  if (command === 'voice_configuration') return structuredClone(voiceConfig);
  if (command === 'voice_save_profile') {
    const input = args.input as VoiceProfileInput;
    const previous = voiceConfig.profiles.find(p => p.id === input.id);
    const { key, ...publicInput } = input;
    const profile = { ...publicInput, id: input.id ?? `voice-profile-${++voiceSequence}`, hasKey: key === undefined ? (previous?.endpoint === input.endpoint && previous?.hasKey) || false : key.length > 0 };
    voiceConfig.profiles = [...voiceConfig.profiles.filter(p => p.id !== profile.id), profile];
    return structuredClone(voiceConfig);
  }
  if (command === 'voice_select_profile') {
    if (args.profileId !== null && !voiceConfig.profiles.some(p => p.id === args.profileId)) throw new Error('Speech profile no longer exists.');
    voiceConfig.selectedProfileId = args.profileId;
    if (args.profileId) voicePreferences.destination = { profileId: args.profileId };
    else if (typeof voicePreferences.destination === 'object') voicePreferences.destination = 'off';
    return structuredClone(voiceConfig);
  }
  if (command === 'voice_delete_profile') {
    voiceConfig.profiles = voiceConfig.profiles.filter(p => p.id !== args.profileId);
    if (voiceConfig.selectedProfileId === args.profileId) voiceConfig.selectedProfileId = null;
    if (typeof voicePreferences.destination === 'object' && voicePreferences.destination.profileId === args.profileId) voicePreferences.destination = 'off';
    return structuredClone(voiceConfig);
  }
  if (command === 'voice_cancel') {
    if (!args.captureId && !args.requestId) throw new Error('A captureId or requestId is required.');
    if (args.requestId) {
      voiceCancelledRequests.add(args.requestId);
      // Bound preview tombstones just as native bounds request bookkeeping.
      if (voiceCancelledRequests.size > 64) voiceCancelledRequests.delete(voiceCancelledRequests.values().next().value!);
      const pending = voicePendingStarts.get(args.requestId);
      if (pending) pending.cancelled = true;
      voicePendingStarts.delete(args.requestId);
    }
    for (const [captureId, capture] of voiceCaptures) {
      if (captureId !== args.captureId && capture.requestId !== args.requestId) continue;
      clearInterval(capture.timer); capture.timer = 0; capture.cancelled = true;
      voiceCaptures.delete(captureId);
      emit('voice-event', { captureId, requestId: capture.requestId, phase: 'cancelled', elapsedMs: 0, level: 0 });
    }
    return null; // Repeated cancel and a request cancelled before reservation are harmless.
  }
  if (command === 'voice_start') {
    // Like native: without a profileId the saved destination decides (a profile, the local model, or "off").
    const destination = args.profileId ? { profileId: args.profileId } : voicePreferences.destination;
    if (destination === 'off') throw new Error('Voice input is off. Turn it on in Settings → Voice.');
    const localModel = destination === 'local' ? voiceLocalCatalog.models.find(item => item.active && item.state === 'installed') : undefined;
    if (destination === 'local' && !localModel) throw new Error(voiceLocalCatalog.models.some(item => item.state === 'installed')
      ? 'Select a downloaded model in Settings → Voice to dictate on this device.' : 'Download a speech model in Settings → Voice to dictate on this device.');
    const profileId = typeof destination === 'object' ? (args.profileId ?? voiceConfig.selectedProfileId) : null;
    const profile = localModel
      ? { id: 'local', name: localModel.name, provider: 'custom' as const, endpoint: 'local://this-device', model: localModel.id, language: null, hasKey: false }
      : voiceConfig.profiles.find(p => p.id === profileId);
    if (!profile) throw new Error('Choose a speech profile first.');
    if (profile.provider !== 'custom' && !profile.hasKey) throw new Error('Add a speech API key in Settings before recording.');
    if (voiceCancelledRequests.has(args.requestId)) throw new Error('Voice input was cancelled.');
    if (voicePendingStarts.size || voiceCaptures.size) throw new Error('A recording is already active.');
    const snapshot = structuredClone(profile);
    if (localModel) voiceLocalRoutes.set(args.requestId, localModel.id);
    const pending = { cancelled: false, stage: 'permission' };
    voicePendingStarts.set(args.requestId, pending);
    await voiceStartBarrier(args.requestId, 'permission');
    if (pending.cancelled || voiceCancelledRequests.has(args.requestId)) throw new Error('Recording cancelled before permission completed.');
    pending.stage = 'device';
    await voiceStartBarrier(args.requestId, 'device');
    if (pending.cancelled || voiceCancelledRequests.has(args.requestId)) throw new Error('Recording cancelled before device startup.');
    const captureId = `voice-capture-${++voiceSequence}`;
    const capture = { requestId: args.requestId, started: Date.now(), timer: 0, cancelled: false, profile: snapshot };
    let tick = 0;
    capture.timer = window.setInterval(() => {
      if (voiceStartGates.has(capture.requestId) || w.__voiceManualLevels) return;
      const seconds = tick++ / 20;
      const level = Math.max(0, Math.sin(seconds * 2.4)) * (.08 + .56 * Math.abs(Math.sin(seconds * 13.7)));
      const event: VoiceEvent = { captureId, requestId: capture.requestId, phase: 'recording', elapsedMs: Date.now() - capture.started, level };
      emit('voice-event', event);
    }, 50);
    voiceCaptures.set(captureId, capture);
    pending.stage = 'reply';
    await voiceStartBarrier(args.requestId, 'reply');
    voicePendingStarts.delete(args.requestId);
    // Even a cancelled reply may already be in flight. The UI must cancel/ignore it again.
    return { captureId };
  }
  const capture = voiceCaptures.get(args.captureId);
  if (!capture) throw { message: 'Recording is no longer available.', retryable: false } satisfies VoiceFailure;
  clearInterval(capture.timer); capture.timer = 0;
  // The window close already transcribed it: Stop joins that result.
  if (command === 'voice_stop' && capture.closedText !== undefined) {
    if (w.__voiceHold) await new Promise<void>(resolve => { w.__voiceRelease = resolve; });
    voiceCaptures.delete(args.captureId);
    return { captureId: args.captureId, text: capture.closedText };
  }
  if (command === 'voice_stop' || command === 'voice_retry') {
    emit('voice-event', { captureId: args.captureId, requestId: capture.requestId, phase: 'transcribing', elapsedMs: w.__voiceRecordedMs ?? Date.now() - capture.started, level: 0 });
    if (w.__voiceHold || voiceScenario === 'delayed') await new Promise<void>(resolve => { w.__voiceRelease = resolve; });
    else await new Promise(resolve => setTimeout(resolve, 180));
    if (voiceScenario === 'no-audio' && command === 'voice_stop' && !w.__voiceText) {
      const message = 'No audio captured. Record again.';
      voiceCaptures.delete(args.captureId);
      emit('voice-event', { captureId: args.captureId, requestId: capture.requestId, phase: 'error', elapsedMs: 0, level: 0, message });
      // Let a generic event paint before the authoritative terminal rejection.
      if (w.__voiceTerminalDelay) await new Promise(resolve => setTimeout(resolve, w.__voiceTerminalDelay));
      throw { message, retryable: false } satisfies VoiceFailure;
    }
    if ((voiceScenario === 'failure' && command === 'voice_stop') || w.__voiceFailNext || (voiceScenario === 'invalid-key' && !capture.profile.hasKey)) {
      w.__voiceFailNext = false;
      const message = w.__voiceErrorText ?? (voiceScenario === 'invalid-key' ? 'Speech key rejected. Retry uses original settings. To use corrected settings, discard and record again.' : 'Speech service unavailable. Retry uses original settings, or record again.');
      emit('voice-event', { captureId: args.captureId, requestId: capture.requestId, phase: 'error', elapsedMs: 0, level: 0, message });
      throw { message, retryable: true } satisfies VoiceFailure;
    }
    // Return an already in-flight result after cancellation to exercise stale-result guards.
    if (!capture.cancelled) voiceCaptures.delete(args.captureId);
    return { captureId: args.captureId, text: w.__voiceText ?? (voiceScenario === 'empty' ? '' : 'A dictated draft.') };
  }
  throw new Error(`Unknown voice command: ${command}`);
}

const botProjectIds = new Set<string>();
const OPEN_PAGE_LIMIT = 50, PAGE_LIMIT = 100, OPEN_PAGE_MAX_BYTES = 512 * 1024, PAGE_MAX_BYTES = 2 * 1024 * 1024, MIN_PAGE_MAX_BYTES = 160 * 1024;
const previewEncoder = new TextEncoder();
const loomStats: LoomTelemetry = { observedSessions: 0, foldedText: 0, foldedTools: 0, writePaths: 0, compiledSegments: 0 };
const mib = 1024 * 1024;
const governorStats: LoomMemoryGovernorStats = {
  used: 0, cap: 384 * mib, peak: 0, denied: 0,
  classes: [
    ['McpIngress', 0, 64 * mib], ['StreamTails', 0, 64 * mib], ['ToolImages', 0, 256 * mib],
    ['TurnSnapshots', 0, 128 * mib], ['RenderCache', 0, 64 * mib], ['StrataBuffers', 0, 64 * mib],
  ],
};
// One inert run per line, with the native palette for diff prefixes. Wire
// offsets are UTF-16 even though the source following the header is UTF-8.
function previewHighlights(language: string, source: string): Uint8Array {
  if (!/^(rust|rs|typescript|ts|tsx|javascript|js|jsx|python|py|json|css|html|diff|patch|shell|sh|bash|zsh)$/i.test(language)) {
    throw new Error('Unsupported highlight language');
  }
  const text = previewEncoder.encode(source), diff = /^(diff|patch)$/i.test(language);
  if (text.length > mib) throw new Error('Highlight input too large');
  let count = source && !source.endsWith('\n') ? 1 : 0;
  for (const byte of text) if (byte === 10) count++;
  if (count > 65_536) throw new Error('LGP1 run limit');
  const bytes = new Uint8Array(20 + text.length + 9 * count), view = new DataView(bytes.buffer);
  bytes.set([76, 71, 80, 49, 1]);
  view.setUint32(8, text.length, true);
  view.setUint32(12, count, true);
  bytes.set(text, 16);
  for (let start = 0, at = 16 + text.length; start < source.length; at += 9) {
    const end = source.indexOf('\n', start) + 1 || source.length;
    view.setUint32(at, start, true);
    view.setUint32(at + 4, end - start, true);
    if (diff) {
      const header = source.startsWith('@@', start) || source.startsWith('diff ', start) ||
        source.startsWith('+++ ', start) || source.startsWith('--- ', start);
      bytes[at + 8] = header ? 11 : source[start] === '+' ? 9 : source[start] === '-' ? 10 : 0;
    }
    start = end;
  }
  let crc = -1;
  for (const byte of bytes.subarray(0, -4)) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++) crc = (crc >>> 1) ^ (crc & 1 ? 0x82f63b78 : 0);
  }
  view.setUint32(bytes.length - 4, ~crc, true);
  return bytes;
}
const coldSummaries = new Map<string, string>();
// Literal phrase with a last-token prefix, without a SQLite dependency.
const coldTokens = (text: string) => text.toLowerCase().match(/[\p{L}\p{N}]+/gu)?.join(' ') ?? '';
// Seal (or reseal, replacing) a settled task's cold summary, as native archive and seal do.
function sealPreviewCold(id: string) {
  const task = sessions.find(s => s.id === id);
  if (!task || task.draft || task.status === 'running' || task.status === 'waiting') return false;
  const rows = (messages[id] ?? []).filter(m => ['user', 'assistant', 'worker', 'coordination'].includes(m.role));
  coldSummaries.set(id, coldTokens(rows.map(m => m.content).join('\n')));
  return true;
}
// Exercise the binary transport with a small Markdown subset. Unrecognized
// syntax (including HTML) stays inert text, just as on the native wire.
function previewLoomSegment(markdown: string): Uint8Array {
  const strings: string[] = [], ops: RenderOp[] = [];
  for (const block of markdown.trim().split(/\r?\n\s*\r?\n/)) {
    if (!block) continue;
    const heading = /^(#{1,4}) (.+)$/.exec(block);
    ops.push({ op: 'OpenAllowedTag', tagId: heading ? 8 + heading[1].length : 0 },
      { op: 'Text', strIdx: strings.push(heading?.[2] ?? block) - 1 }, { op: 'Close' });
  }
  return encodeRenderSegment({ strings, ops });
}
function isBotProject(projectList: Project[], projectId: string): boolean {
  return botProjectIds.has(projectId) || Boolean(projectList.find(project => project.id === projectId)?.path.startsWith('/Users/you/PandaCode Bots/'));
}
/** What `list_projects` and `list_sessions` return (bootstrap_state reads both at once). */
function listedProjects(): Project[] { return projects.map((project, index) => ({ ...project, addedOrder: index + 1 })); }
function listedSessions(): Session[] { sessions.forEach(settleDraft); return [...sessions].filter(task => !task.draft).sort(compareThreadOrder).map(taskSummary); }
function previewWorkspaceImage(path: unknown): string {
  // Match native `workspace_image`: raster images only, never SVG.
  if (!/\.(png|jpe?g|gif|webp)$/i.test(String(path)) || String(path).includes('..')) throw new Error('Only PNG, JPEG, GIF and WebP images can be shown');
  return 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
}
export async function invoke<T>(command: string, args: Record<string, any>): Promise<T> {
  if (command.startsWith('local_models_') || command.startsWith('local_monitor_')) return invokeLocalModels<T>(command, args, emit);
  if (command.startsWith('voice_')) return await previewVoice(command, args) as T;
  if (command === 'computer_apps') {
    // Running GUI apps for `@` mentions (app-mentions.ts); recorded like the other computer calls.
    ((window as any).__computerCalls ??= []).push({ command, args });
    return [{ name: 'Notes', bundleId: 'com.apple.Notes' }, { name: 'Safari', bundleId: 'com.apple.Safari' }, { name: 'Visual Studio Code', bundleId: 'com.microsoft.VSCode' }] as T;
  }
  if (command === 'computer_status') {
    // Read when the command runs, like the rest of the mock's status.
    const open = { approvals: computerPending('approvals'), handoffs: computerPending('handoffs') };
    return { ...(await invokeComputer<Record<string, unknown>>(command, args)), ...open } as T;
  }
  if (command.startsWith('computer_')) return invokeComputer<T>(command, args);
  if (/^schedules?_|^scheduler_/.test(command)) return (await import('./preview-schedules')).invokeSchedules<T>(command, args, {
    sessions: () => sessions.map(s => ({ id: s.id, title: s.title, projectId: s.projectId })),
    projects: () => projects,
    emit,
    send: async (sessionId, text) => { await invoke('send_message', { sessionId, text }); },
  });
  if (command.startsWith('tray_')) return trayCommand(command, args) as T;
  // Sample custom stylesheet (#637): a file exists, with a rule the preview can draw.
  if (command === 'user_stylesheet_read') return { path: '/home/you/.local/share/ai.pandacode.desktop/user.css', exists: true, bytes: 56, css: '/* Browser preview sample. */\n.preview-note{color:inherit}' } as T;
  // An if chain, not a switch: specs patch the first command switch in this file to record calls.
  if (command.startsWith('agents_dock_')) return previewAgentsDock<T>(command, args);
  if (command.startsWith('bambooed_')) return previewBambooed(command) as T;
  if (command.startsWith('crash_') || command === 'set_crash_restart_enabled' || command === 'sessions_missing') return (await import('./preview-crash')).previewCrash<T>(command, args, sessions.map(task => task.id));
  if (command === 'app_version' || command.startsWith('web_server_')) return (await import('./preview-web-server')).invokeWebServer<T>(command, args, emit);
  if (command.startsWith('notifications_')) return previewNotifications<T>(command, args);
  if (command.startsWith('jj_')) return (await import('./preview-jj')).invokeJj<T>(command, args);
  if (command.includes('moodboard')) return (await import('./preview-moodboards')).invokeMoodboards<T>(command, args);
  if (command === 'set_project_icon' || command === 'project_icon_choice' || (command === 'project_icon' && hasChosenProjectIcon(args.projectId))) return invokeProjectIcons<T>(command, args, projects);
  if (command === 'bots_list' || command.startsWith('bot_')) return invokeBots<T>(command, args, {
    invoke, emit,
    addProject: name => { const p = { id: crypto.randomUUID(), name, path: `/Users/you/PandaCode Bots/${name.toLowerCase().replace(/[^a-z0-9]+/g, '-')}` }; projects.push(p); botProjectIds.add(p.id); return p; },
  });
  if (command === 'remote_device_grants' || command === 'remote_set_device_grant' || command.startsWith('remote_pair_')) return (await import('./preview-grants')).previewGrants(command, args) as T;
  if (command === 'remote_diagnostics' || command === 'remote_diagnostics_export') return (await import('./preview-diagnostics')).previewDiagnostics(command, args) as T;
  if (command === 'list_files' && (window as any).__filesFail) {
    // Test seam: `__filesFail` fails folder reads like a moved project folder; relink_project clears it.
    throw new Error('Project folder is unavailable: No such file or directory (os error 2)');
  }
  if (command === 'remote_reconnect') {
    // Tests steer it: `__remoteReconnectHold` waits for `__remoteReconnectRelease()`, `__remoteReconnectFail` is an error text.
    const w = window as any; w.__remoteReconnects = (w.__remoteReconnects ?? 0) + 1;
    if (w.__remoteReconnectHold) await new Promise<void>(resolve => { w.__remoteReconnectRelease = () => { w.__remoteReconnectHold = false; resolve(); }; });
    if (w.__remoteReconnectFail) { const failure = w.__remoteReconnectFail; w.__remoteReconnectFail = undefined; throw new Error(failure); }
    return undefined as T;
  }
  if (command === 'remote_repo_check') {
    const w = window as any;
    (w.__remoteRepoChecks ??= []).push(args);
    if (w.__remoteRepoCheckManual) await new Promise<void>(resolve => { w.__remoteRepoCheckRelease = () => { w.__remoteRepoCheckManual = false; resolve(); }; });
    // `window.__remoteBehind` lets tests make GitHub lag this computer.
    const repo = previewGithub.status(args.projectId).repo, behind = w.__remoteBehind ?? {};
    return { repo: repo?.nameWithOwner ?? null, branch: git.branch, ahead: behind.ahead ?? 0, dirty: behind.dirty ?? false, pushed: behind.pushed ?? true } as T;
  }
  if (command === 'remote_cancel_start') {
    const w = window as any;
    (w.__remoteCancelStarts ??= []).push(args);
    if (w.__remoteCancelStartFail) throw new Error(w.__remoteCancelStartFail);
    if (w.__remoteCancelStartHold) await new Promise<void>(resolve => { w.__remoteCancelStartRelease = () => { w.__remoteCancelStartHold = false; resolve(); }; });
    const { cancelPreviewRemoteStart } = await import('./preview-remote');
    // `__remoteCancelStartPending`: the host has not answered; `__remoteCancelStartFailLater()` then ends the start with an error frame.
    if (w.__remoteCancelStartPending) {
      w.__remoteCancelStartPending = false;
      const started = (w.__remoteStarts ?? []).at(-1) ?? {};
      w.__remoteCancelStartFailLater = () => { emit('remote://start-progress', { deviceId: started.deviceId, startId: started.startId ?? null, repo: null, stage: 'error', percent: null, detail: 'Start cancelled.' }); cancelPreviewRemoteStart(String(args.sessionId)); };
      return { cancelled: false, pending: true } as T;
    }
    if (!cancelPreviewRemoteStart(String(args.sessionId))) throw new Error('This remote start is no longer active.');
    return { cancelled: true } as T;
  }
  if (command === 'remote_workspace_image') {
    ((window as any).__remoteWorkspaceImages ??= []).push({ sessionId: args.sessionId, path: args.path });
    return previewWorkspaceImage(args.path) as T;
  }
  if (command === 'remote_start_task') {
    // The task runs on the other computer; here it is an ordinary session that names it.
    const targets = await invokeRemote<{ deviceId: string; name: string; online: boolean }[]>('remote_targets', {}, emit);
    const target = targets.find(item => item.deviceId === args.deviceId && item.online);
    if (!target) throw new Error('That computer is offline.');
    ((window as any).__remoteStarts ??= []).push(args);
    // The host's stages (finding, downloading…), shown by src/remote-progress.ts; may fail on request.
    await previewRemoteStart({ ...args, repo: previewGithub.status(args.projectId).repo?.nameWithOwner }, emit);
    const s = args.sessionId ? session(args.sessionId) : await invoke<Session>('create_session', { projectId: args.projectId, provider: args.provider, model: args.model, mode: args.mode });
    Object.assign(session(s.id), { projectId: args.projectId, provider: args.provider, model: args.model, mode: args.mode, reasoningEffort: args.effort, remoteDevice: { id: target.deviceId, name: target.name }, worktreeBranch: args.branch });
    mirrorSynced.set(s.id, id);
    const w = window as any;
    if (w.__remoteStartAmbiguous) {
      // The reply was lost (remote/mirror.rs): the row stays running and waits; `__remoteStartAttach()` lets the host task appear.
      w.__remoteStartAmbiguous = false;
      Object.assign(session(s.id), { status: 'running', draft: false });
      emit('remote://start-progress', { deviceId: args.deviceId, startId: args.startId ?? null, repo: null, stage: 'starting', percent: null, detail: `Waiting for ${target.name}…` });
      const { holdPreviewRemoteStart } = await import('./preview-remote');
      holdPreviewRemoteStart(String(args.sessionId ?? args.startId ?? ''), () => { Object.assign(session(s.id), { remoteDevice: null, status: 'idle', draft: true }); emit('sessions-changed', {}); });
      // `note`: the worktree note `task.startStatus` carries for the resumed start (remote/mirror.rs `resume_start`).
      w.__remoteStartAttach = async (note?: string) => { holdPreviewRemoteStart(String(args.sessionId ?? args.startId ?? ''), undefined); session(s.id).status = 'idle'; await invoke('send_message', { sessionId: s.id, text: args.prompt, imageIds: args.imageIds ?? [] }); emit('sessions-changed', {}); if (note) emit('remote://start-note', { sessionId: s.id, note }); };
      emit('sessions-changed', {});
      return { sessionId: s.id } as T;
    }
    await invoke('send_message', { sessionId: s.id, text: args.prompt, imageIds: args.imageIds ?? [] });
    emit('sessions-changed', {});
    return (w.__remoteStartBusy ? { sessionId: s.id, note: w.__remoteStartBusy } : { sessionId: s.id }) as T;
  }
  if (command.startsWith('remote_') && command !== 'remote_team' && command !== 'remote_worker_messages') return invokeRemote<T>(command, args, emit);
  if (command === 'pandaos_create_install_chat') {
    const result = await invokePandaOs<T>(command, args, createPreviewChat);
    emit('sessions-changed', undefined);
    return structuredClone(result);
  }
  if (command.startsWith('pandaos_')) return invokePandaOs<T>(command, args);
  if ((command === 'architect_enable' || command === 'architect_configure' || command === 'architect_start') && isPreviewInstallChat(args.sessionId)) {
    throw new Error(PANDAOS_INSTALL_TEAM_LOCKED);
  }
  if (command.startsWith('orchestration_')) installMachineChildren();
  if (command === 'orchestration_threads') {
    // The named threads of this task only, whatever their age (at most 64 per call).
    const ids: unknown = args.ids;
    if (!Array.isArray(ids) || ids.length > 64 || ids.some(item => typeof item !== 'string')) throw new Error('Pass at most 64 thread ids.');
    ((window as any).__orchestrationThreadsCalls ??= []).push(ids);
    return machineRows(args.sessionId).filter(row => ids.includes(row.sessionId)) as T;
  }
  if (command === 'orchestration_children') { (window as any).__orchestrationChildrenCalls = ((window as any).__orchestrationChildrenCalls ?? 0) + 1; const wait = (window as any).__orchestrationChildrenDelay; if (wait) await new Promise(done => setTimeout(done, wait)); return machineChildren(args.sessionId) as T; }
  if (command.startsWith('orchestration_')) return invokeRemote<T>(command, args, emit);
  if (command === 'stop_session' && machineParents.has(args.sessionId)) machineStopped.add(args.sessionId);
  if (command === 'cloud_agent_targets') return previewCloud.agentTargets() as T;
  if (command === 'cloud_agent_set_claude_token') { if (!String(args.token ?? '').trim()) throw new Error('Paste the token from claude setup-token.'); return null as T; }
  if (command === 'cloud_agent_start') {
    // The agent runs on a cloud machine; here the machine is prepared on a timer, then the prompt is sent.
    const target = previewCloud.agentTargets().find(item => item.provider === args.provider && item.ready);
    if (!target) throw new Error('Connect this provider in Settings → Cloud first.');
    ((window as any).__cloudStarts ??= []).push(args);
    const s = args.sessionId ? session(args.sessionId) : await invoke<Session>('create_session', { projectId: args.projectId, provider: args.harness, model: args.model, mode: args.mode });
    Object.assign(s, { provider: args.harness, model: args.model, mode: args.mode, reasoningEffort: args.effort, draft: false, worktreeBranch: `pandacode/cloud-${s.id.slice(0, 8)}`, cloud: { provider: target.provider, label: target.label, machine: `${target.provider}:pc-${s.id.slice(0, 8)}`, stage: 'creating', detail: null } });
    const stages = ['installing', 'credentials', 'uploading', 'running'] as const;
    stages.forEach((stage, index) => setTimeout(async () => {
      cloudStage(s, stage);
      if (stage === 'running') { await invoke('send_message', { sessionId: s.id, text: args.prompt }); cloudStage(s, 'ready'); }
    }, (index + 1) * CLOUD_STEP_MS));
    emit('sessions-changed', {});
    return structuredClone(s) as T;
  }
  if (command === 'cloud_agent_action') {
    const s = session(args.sessionId);
    if (!s.cloud) throw new Error('This task does not run on a cloud machine.');
    ((window as any).__cloudActions ??= []).push(args.action);
    // `window.__cloudActionFail` lets tests make one action fail like the provider would.
    if ((window as any).__cloudActionFail === args.action) throw new Error(`${s.cloud.label} could not ${args.action} the machine (HTTP 503).`);
    if (args.action === 'sync') { cloudStage(s, 'syncing'); setTimeout(() => cloudStage(s, 'ready'), CLOUD_STEP_MS); }
    else if (args.action === 'retry') cloudStage(s, 'ready');
    else if (args.action === 'stop') cloudStage(s, 'stopped');
    else if (args.action === 'delete') { s.cloud = { ...s.cloud, machine: null }; cloudStage(s, 'stopped', 'Machine deleted'); }
    else if (args.action !== 'open') throw new Error('Unknown cloud action.');
    return null as T;
  }
  if (command === 'capabilities_inventory' || command === 'cache_alignment') return previewCapabilities(command) as T;
  if (command.startsWith('recipes_')) { const r = recipesCommand(command, args); if (r.handled) return r.result as T; }
  let result: unknown;
  switch (command) {
    case 'get_tool_output': {
      const row = messages[String(args.sessionId)]?.find(m => m.id === args.messageId && m.role === 'tool');
      result = null;
      if (row) {
        try {
          const output = JSON.parse(row.content)?.output;
          if (typeof output === 'string') result = output;
        } catch { /* Legacy tool rows may contain plain text. */ }
      }
      break;
    }
    case 'loom_set_observed_sessions': {
      const observed = new Set<string>(args.visible.filter(Boolean));
      if (args.inspector) observed.add(args.inspector);
      loomStats.observedSessions = observed.size;
      break;
    }
    case 'loom_compile_segment': {
      const segment = previewLoomSegment(args.markdown);
      loomStats.compiledSegments++;
      return segment as T;
    }
    case 'loom_compile_highlights': result = previewHighlights(args.language, args.source); break;
    case 'loom_memory_governor_stats': result = governorStats; break;
    case 'loom_interference_report': result = []; break; // Sample workspaces have no overlapping writes.
    case 'loom_seal_session_cold': {
      if (!sealPreviewCold(session(args.sessionId).id)) throw new Error('Only a settled task can be sealed.');
      break;
    }
    case 'loom_search_cold': {
      const phrase = coldTokens(args.query);
      result = phrase ? [...coldSummaries].filter(([, text]) => (' ' + text).includes(' ' + phrase))
        .map(([id]) => id).slice(0, Math.min(args.limit ?? 20, 2000)) : [];
      break;
    }
    case 'loom_telemetry': result = loomStats; break;
    case 'check_agent_updates': result = providers.filter(provider => provider.installed && !['glm', 'mimo', 'alibaba'].includes(provider.id)).map(provider => {
      const version = provider.version?.match(/\d+\.\d+\.\d+/)?.[0] ?? null;
      return { provider: provider.id, name: provider.name, providers: provider.id === 'claude' ? ['claude', 'glm', 'mimo', 'alibaba'] : [provider.id], installedVersion: version, latestVersion: version, status: 'current', method: null, canUpdate: false, message: 'Browser preview · installed agents are checked in the desktop app.', checkedAt: Date.now(), docsUrl: null };
    }); break;
    case 'update_agent': throw new Error('Agent updates are available in the desktop app.');
    case 'jev_configuration': result = { enabled: false, decisionsEnabled: false, decisionProvider: 'typesafe', decisionModel: '', decisionBaseUrl: 'http://127.0.0.1:8000', openrouterKeySaved: false, pythonPath: '', chromePath: '', textModel: 'inception/mercury-2.5', textBaseUrl: 'https://openrouter.ai/api/v1', typesafeKeySaved: false, textKeySaved: false }; break;
    case 'jev_doctor': result = { ready: false, pythonVersion: '', jevVersion: '', chromePath: '', issues: ['Jev runs in the desktop app. This browser preview does not launch browsers or contact model APIs.'] }; break;
    case 'jev_status': result = { browserTests: 'off', decisions: 'off', runtimeInstalled: false, issues: ['Jev runs in the desktop app. This browser preview does not launch browsers.'] }; break;
    case 'jev_decision_models': result = args?.provider === 'openrouter' ? [{ id: 'typesafe/jev-1.14', name: 'TypeSafe: Jev 1.14' }, { id: 'cloudflare/clef-flash', name: 'Cloudflare: Clef Flash' }] : args?.provider === 'laya' ? [{ id: 'laya-system-one', name: 'laya-system-one' }] : [{ id: 'jev-1.13.0', name: 'jev-1.13.0' }]; break;
    case 'jev_list_runs': case 'jev_assist_list': result = []; break;
    case 'jev_watch_run': break; // Preview never starts Chrome or contacts model providers.
    case 'jev_assist_prepare': {
      const task = session(args.sessionId);
      const request = args.request as {kind: string; query?: string; rules?: string[]};
      const all = (messages[task.id] ?? []).filter(m => m.role === 'user' || m.role === 'assistant');
      const evidence = all.slice(-16).map(m => ({id:String(m.id),label:m.role === 'user' ? 'You' : 'Agent',text:m.content.slice(0,1200),truncated:m.content.length>1200,source:'conversation',origin:'claim',bytes:new TextEncoder().encode(m.content).length}));
      const manifest: {id:string;label:string;source:string;origin:string;status:string;bytes?:number;sentBytes?:number;reason?:string}[] = evidence.map(m => ({id:m.id,label:m.label,source:'conversation',origin:'claim',status:m.truncated ? 'shortened' : 'included',bytes:m.bytes,sentBytes:new TextEncoder().encode(m.text).length,...(m.truncated ? {reason:'shortened to the per-source excerpt cap'} : {})}));
      if (all.length > 16) manifest.push({id:'older_messages',label:'Older conversation messages',source:'conversation',origin:'claim',status:'omitted',reason:'outside the recent-message window'});
      result = {kind:request.kind,title:'Jev assistance',query:request.query ?? '',rules:request.rules ?? [],evidence,candidateCount:evidence.length,inputBytes:new TextEncoder().encode(JSON.stringify({evidence,manifest})).length,truncated:all.length>16||evidence.some(item=>item.truncated),enabled:false,keySaved:false,fingerprint:'preview',manifest}; break;
    }
    case 'jev_assist_run': case 'jev_assist_save_rules': throw new Error('Jev assistance is an optional desktop add-on. This preview does not call model APIs.');
    case 'jev_save_configuration': case 'jev_install_runtime': case 'jev_start': case 'jev_cancel': case 'jev_read_run': throw new Error('Jev browser testing is available in the desktop app.');
    case 'harness_privacy': result = previewPrivacy(); break;
    case 'harness_privacy_set': {
      if (typeof args.off !== 'boolean') throw new Error('Choose on or off.');
      previewTelemetryOff = args.off; result = previewPrivacy(); break;
    }
    case 'provider_set_claude_cli_refresh': previewClaudeRefresh = Boolean(args.enabled); return invoke<T>('provider_configuration', {});
    case 'provider_set_claude_code_mode': previewClaudeCodeMode = Boolean(args.enabled); return invoke<T>('provider_configuration', {});
    case 'provider_set_claude_connection_mode': {
      if (!['inherit', 'subscription'].includes(args.mode)) throw new Error('Choose a Claude connection mode.');
      previewClaudeMode = args.mode; return invoke<T>('provider_configuration', {});
    }
    case 'connections_list': result = previewConnections; break;
    case 'connection_save': result = previewSaveConnection(args.connection); break;
    case 'connection_delete': {
      const tasks = Object.fromEntries(Object.entries(previewConnections.tasks).filter(([, id]) => id !== args.id));
      previewConnections = { ...previewConnections, connections: previewConnections.connections.filter(c => c.id !== args.id), tasks }; result = previewConnections; break;
    }
    case 'connection_pool_set': {
      if (!['claude', 'codex'].includes(args.provider)) throw new Error('Account pools are available for Claude Code and Codex.');
      const pools = (previewConnections.pools ?? []).filter(p => p !== args.provider);
      previewConnections = { ...previewConnections, pools: args.enabled ? [...pools, args.provider] : pools }; result = previewConnections; break;
    }
    case 'connection_new_account': {
      if (args.provider === 'commandcode') throw new Error('Add a Command Code account by adding a connection with its own API key.');
      if (!['claude', 'codex'].includes(args.provider)) throw new Error('Account pools are available for Claude Code and Codex.');
      const [label, variable, login] = args.provider === 'codex' ? ['Codex', 'CODEX_HOME', 'codex login'] : ['Claude', 'CLAUDE_CONFIG_DIR', 'claude auth login'];
      const taken = new Set(previewConnections.connections.map(c => c.configDir));
      let n = 2; while (taken.has(`/Users/sample/.${args.provider}-pandacode-${n}`)) n++;
      const configDir = `/Users/sample/.${args.provider}-pandacode-${n}`;
      const snapshot = previewSaveConnection({ provider: args.provider, name: `${label} account ${n}`, configDir });
      previewSignedOut = [...previewSignedOut, snapshot.connections.at(-1)!.id];
      result = { snapshot, id: snapshot.connections.at(-1)!.id, configDir, command: `${variable}='${configDir}' ${login}` }; break;
    }
    case 'connection_pool_member_set': {
      if (!['claude', 'codex'].includes(args.provider) || (args.id && !previewConnections.connections.some(c => c.id === args.id && c.provider === args.provider))) throw new Error('This account is not in the pool.');
      const key = `${args.provider}/${args.id}`, excluded = (previewConnections.poolExcluded ?? []).filter(k => k !== key);
      previewConnections = { ...previewConnections, poolExcluded: args.included ? excluded : [...excluded, key] }; result = previewConnections; break;
    }
    case 'account_sign_in_start': {
      // Claude asks for an optional pasted code; Codex finishes on its own after a moment, as when the browser completes.
      const connection = previewConnections.connections.find(c => c.id === args.id);
      if (!connection || !['claude', 'codex'].includes(connection.provider)) throw new Error('One-click sign-in is available for Claude Code and Codex accounts.');
      if (previewSignIns.has(args.id)) throw new Error('This account is already signing in.');
      const id = String(args.id), codex = connection.provider === 'codex', url = codex ? 'https://auth.openai.com/oauth/authorize?preview=1' : 'https://claude.com/cai/oauth/authorize?preview=1';
      previewSignIns.set(id, window.setTimeout(() => {
        emit('account-sign-in', { id, state: 'waiting', url });
        if (codex) previewSignIns.set(id, window.setTimeout(() => previewSignInDone(id), 1500));
        else emit('account-sign-in', { id, state: 'needs-code', url });
      }, 50));
      result = undefined; break;
    }
    case 'account_sign_in_code': {
      if (!previewSignIns.has(args.id)) throw new Error("This account isn't signing in.");
      const code = String(args.code ?? '').trim();
      if (!code || code.length > 4096 || /[\u0000-\u001f\u007f]/.test(code)) throw new Error('Paste the code the sign-in page shows: one line, up to 4096 characters.');
      previewSignInDone(args.id); result = undefined; break;
    }
    case 'account_sign_in_cancel': {
      const timer = previewSignIns.get(args.id); if (timer === undefined) throw new Error("This account isn't signing in.");
      window.clearTimeout(timer); previewSignIns.delete(args.id);
      setTimeout(() => emit('account-sign-in', { id: args.id, state: 'failed', message: 'Sign-in cancelled.' }), 0); result = undefined; break;
    }
    case 'account_pool_clear': previewPoolCleared = [...previewPoolCleared, `${args.provider}/${args.id}`]; result = undefined; break;
    case 'account_pool_status': {
      // The default setup is near its limit and running one task, the first connection is out until tomorrow and a
      // connection sharing the default setup's folder is the same login, so every state shows.
      const ids = ['', ...previewConnections.connections.filter(c => c.provider === args.provider).map(c => c.id)];
      const cleared = (id: string) => previewPoolCleared.includes(`${args.provider}/${id}`);
      const commandcode = args.provider === 'commandcode';
      const sameAs = (id: string) => {
        const connection = previewConnections.connections.find(c => c.id === id);
        return id && !(commandcode ? previewCommandCodeOwnKey(connection) : connection?.configDir) ? '' : null;
      };
      // Identity is read from each account's local login files natively; the preview names sample addresses.
      const plans = commandcode ? ['Pro', 'Pro'] : args.provider === 'codex' ? ['Pro', 'Plus'] : ['Max', 'Pro'];
      // A same-login connection reads the default setup's login files, so it shows that identity.
      const who = (id: string, i: number) => previewSignedOut.includes(id) ? { email: null, plan: null } : (commandcode || i > 1) && sameAs(id) === '' ? { email: 'you@example.com', plan: plans[0] } : { email: i === 0 ? 'you@example.com' : `${(previewConnections.connections.find(c => c.id === id)?.name ?? id).toLowerCase().replace(/[^a-z0-9]+/g, '.')}@example.com`, plan: plans[i % 2] };
      result = ids.map((id, i) => ({ id, ...who(id, i), signedIn: !previewSignedOut.includes(id), excluded: (previewConnections.poolExcluded ?? []).includes(`${args.provider}/${id}`), sameAs: commandcode || i > 1 ? sameAs(id) : null, active: i === 0 ? 1 : 0, nearUntil: !commandcode && i === 0 && !cleared(id) ? Date.now() + 1_800_000 : null, limitedUntil: !commandcode && i === 1 && !cleared(id) ? previewHoldUntil : null, limitedWindow: !commandcode && i === 1 && !cleared(id) ? 'seven_day' : null })); break;
    }
    case 'connection_assign': {
      if (args.connectionId && !previewConnections.connections.some(c => c.id === args.connectionId)) throw new Error('This connection no longer exists.');
      const { [args.sessionId]: _previous, ...tasks } = previewConnections.tasks;
      previewConnections = { ...previewConnections, tasks: args.connectionId ? { ...tasks, [args.sessionId]: args.connectionId } : tasks }; result = previewConnections; break;
    }
    case 'provider_claude_status': result = {mode: previewClaudeMode, source: 'Saved Claude login', environmentVariables: [], endpoint: null, savedLogin: 'signedIn', conflict: false}; break;
    case 'agent_usage_asking_claude': result = Object.fromEntries(((args.connections ?? []) as string[]).map(id => [id, { asking: false, saved: null }])); break;
    case 'usage_ledger': result = sampleUsageLedger(); break;
    case 'prompt_activity': result = sampleUsageLedger().rows.filter((_, i) => i % 3 === 0).map(row => [row[0], i2p(row[1]), 1 + (row[0] % 7)]); break;
    case 'agent_usage': {
      const provider = String(args.provider);
      if (provider === 'deepseek') {
        result = { provider, status: 'ready', checkedAt: Date.now(), stale: false, plan: null, windows: [],
          source: 'Sample limits for the browser preview. No provider request was made.',
          message: 'Balance CNY 110.00 (granted 10.00, topped up 100.00).' };
        break;
      }
      if (provider === 'commandcode') {
        const connection = previewConnections.connections.find(item => item.provider === provider && item.id === args.connection);
        // Connections without their own API key share the default login and its usage.
        const variation = previewCommandCodeOwnKey(connection) ? 1 + Array.from(connection!.id).reduce((sum, char) => sum + char.charCodeAt(0), 0) % 7 : 0;
        const shortUsed = 1.30 + variation * 0.10, weeklyUsed = 9.40 + variation * 0.20;
        const includedUsed = 1.30 + variation * 0.50, includedLeft = 70 - includedUsed;
        const topUpUsed = 4.50 + variation * 0.25, topUpLeft = 30 - topUpUsed;
        const now = Date.now();
        result = { provider, status: 'ready', checkedAt: now, stale: false,
          email: variation ? `${connection!.name.toLowerCase().replace(/[^a-z0-9]+/g, '.')}@example.com` : 'you@example.com',
          plan: 'Pro',
          windows: [
            { label: '5-hour', usedPercent: shortUsed / 14 * 100, resetsAt: new Date(now + 2 * 3_600_000).toISOString(), detail: `${shortUsed.toFixed(2)} of 14.00 used · ${(14 - shortUsed).toFixed(2)} left` },
            { label: 'Weekly', usedPercent: weeklyUsed / 50 * 100, resetsAt: new Date(now + 3 * 86_400_000).toISOString(), detail: `${weeklyUsed.toFixed(2)} of 50.00 used · ${(50 - weeklyUsed).toFixed(2)} left` },
            { label: 'Included credits', usedPercent: includedUsed / 70 * 100, resetsAt: new Date(now + 20 * 86_400_000).toISOString(), detail: `$${includedUsed.toFixed(2)} used · $${includedLeft.toFixed(2)} left` },
            { label: 'Top-up credits', usedPercent: topUpUsed / 30 * 100, resetsAt: null, detail: `$${topUpUsed.toFixed(2)} used · $${topUpLeft.toFixed(2)} left` },
          ], source: 'Sample limits for the browser preview. No provider request was made.',
          message: `Included allowance pays first ($${includedLeft.toFixed(2)} left); top-up credits cover overflow ($${topUpLeft.toFixed(2)} left).` };
        break;
      }
      // A named connection gets its own sample: the first has used its whole week (held until previewHoldUntil), the
      // second is near its 5-hour limit, a third is light and a new one fresh.
      const ownIndex = args.connection ? previewConnections.connections.filter(item => item.provider === provider).findIndex(item => item.id === args.connection) : -1;
      // A connection without its own folder is the default setup's login, so it reports the same numbers.
      const ownLogin = Boolean(previewConnections.connections.find(item => item.id === args.connection)?.configDir);
      const connectionUsage = args.connection && ownLogin ? ([[81, 100], [93, 58], [12, 9]][ownIndex] ?? [3, 5]) : null;
      if (args.connection && previewSignedOut.includes(String(args.connection))) {
        result = { provider, status: 'signedOut', checkedAt: Date.now(), stale: false, email: null, plan: null, windows: [], source: null, message: 'Sign in to see limits.' };
        break;
      }
      const supported = ['claude', 'codex', 'kimi', 'glm', 'opencode'].includes(provider);
      result = { provider, status: supported ? 'ready' : 'unsupported', checkedAt: Date.now(), stale: false,
        // Only Codex account/read supplies a usage identity; these are sample addresses, never real credentials.
        email: provider === 'codex' ? (args.connection && ownLogin ? `${(previewConnections.connections.find(item => item.id === args.connection)?.name ?? args.connection).toLowerCase().replace(/[^a-z0-9]+/g, '.')}@example.com` : 'you@example.com') : null,
        plan: provider === 'codex' ? 'Pro' : provider === 'opencode' ? 'Go' : null,
        windows: supported ? [
          { label: provider === 'opencode' ? 'Go rolling window' : '5-hour window', usedPercent: connectionUsage?.[0] ?? (provider === 'codex' ? 38 : 22), resetsAt: new Date(Date.now() + 7200000).toISOString() },
          { label: provider === 'opencode' ? 'Go weekly' : 'Weekly', usedPercent: connectionUsage?.[1] ?? 64, resetsAt: new Date(ownIndex === 0 ? previewHoldUntil : Date.now() + 3 * 86400000).toISOString() },
        ] : [], source: 'Sample limits for the browser preview. No provider request was made.',
        message: supported ? null : 'This harness does not expose account limits. Check its account dashboard.' };
      break;
    }
    case 'provider_configuration': result = previewProviderConfiguration(); break;
    case 'provider_set_environment_variable': case 'provider_set_global_environment_variable': {
      const name = String(args.name ?? ''), value = String(args.value ?? ''), secret = Boolean(args.secret);
      if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name) || name.length > 128) throw new Error('Environment variable names use letters, digits and underscores, and do not start with a digit.');
      if (value.includes('\0') || value.length > 4096) throw new Error(`The value of ${name} is too long or contains NUL.`);
      const vars = args.provider ? previewEnvState.providers[String(args.provider)] ??= [] : previewEnvState.global;
      const existing = vars.find(entry => entry.name === name);
      // The value is kept in memory, but a secret entry is reported without it
      // (previewEnvEntries), so Settings only ever shows a mask.
      if (existing) { existing.secret = secret; existing.value = value; }
      else vars.push({ name, secret, value });
      return invoke<T>('provider_configuration', {});
    }
    case 'provider_remove_environment_variable': case 'provider_remove_global_environment_variable': {
      const name = String(args.name ?? '');
      const vars = args.provider ? previewEnvState.providers[String(args.provider)] : previewEnvState.global;
      const index = vars?.findIndex(entry => entry.name === name) ?? -1;
      if (index >= 0) vars!.splice(index, 1);
      return invoke<T>('provider_configuration', {});
    }
    case 'provider_set_use_global_environment':
      if (args.useGlobal) delete previewEnvState.useGlobal[String(args.provider)];
      else previewEnvState.useGlobal[String(args.provider)] = false;
      return invoke<T>('provider_configuration', {});
    case 'provider_set_mimo_endpoint':
      if (!previewMimoEndpoints.some(entry => entry.id === args.endpoint)) throw new Error('Choose one of the MiMo endpoints listed in Settings.');
      previewMimoEndpoint = args.endpoint;
      result = previewProviderConfiguration(); break;
    case 'provider_save_glm_key': case 'provider_remove_glm_key': case 'provider_save_deepseek_key': case 'provider_remove_deepseek_key': case 'provider_save_commandcode_key': case 'provider_remove_commandcode_key': case 'provider_save_mimo_key': case 'provider_remove_mimo_key': case 'provider_save_alibaba_key': case 'provider_remove_alibaba_key': case 'provider_set_executable': throw new Error('Provider connections can only be changed in the desktop app.');
    case 'turn_change_summary': {
      session(args.sessionId);
      const summary = (messages[String(args.sessionId)] ?? []).find(m => m.turnChanges?.id === args.changeId)?.turnChanges;
      if (!summary) throw new Error('This change summary does not belong to this task.');
      result = structuredClone(summary); break;
    }
    case 'turn_change_diff': result = turnChanges.diff(args.sessionId, args.changeId, args.path); break;
    case 'model_routing_status': result = { ...previewRouting }; break;
    case 'model_routing_configure': previewRouting = { ...previewRouting, ...(args.enabled != null ? { enabled: Boolean(args.enabled) } : {}), ...(args.mode ? { mode: args.mode } : {}), ...(args.minP != null ? { minP: Math.min(0.9, Math.max(0.3, Number(args.minP))) } : {}) }; saveRouting(); result = { ...previewRouting }; break;
    case 'model_routing_prepare': previewRouting = { ...previewRouting, profiler: 'ready', error: null }; saveRouting(); result = { ...previewRouting }; break;
    case 'model_routing_exclusions': result = structuredClone(previewExclusions); break;
    case 'model_routing_set_exclusions': previewExclusions = { providers: [...(args.providers as string[] ?? [])], models: [...(args.models as any[] ?? [])] }; result = structuredClone(previewExclusions); break;
    case 'model_routing_tier_models': result = previewTierModels(args.pool as any[] ?? []); break;
    case 'model_routing_tiers': result = { ...previewTiers }; break;
    case 'model_routing_set_tiers': previewTiers = Object.fromEntries(Object.entries(args.tiers as Record<string, string> ?? {}).filter(([, tier]) => /^[SABCD]$/.test(tier))); result = { ...previewTiers }; break;
    case 'model_health_list': result = previewHealth.map(entry => ({ ...entry })); break;
    case 'model_health_clear': previewHealth = previewHealth.filter(entry => (args.provider != null && entry.provider !== args.provider) || (args.model != null && entry.model !== args.model)); result = previewHealth.map(entry => ({ ...entry })); break;
    case 'model_routing_route': result = previewRoute(String(args.text), args.pool as any[]); break;
    case 'architect_get': result = architect.get(args.sessionId); break;
    case 'architect_configure': {
      result = architect.configure(args.sessionId, args.config, args.architect, args.profileId);
      if (result && args.config?.designMode) {
        result = architect.setDesignMode(args.sessionId, args.config.designMode);
      }
      break;
    }
    case 'architect_set_council': result = architect.setCouncil(args.sessionId, args.council); break;
    case 'architect_council_accept': result = architect.councilAccept(args.sessionId); break;
    case 'architect_set_design_mode': result = architect.setDesignMode(args.sessionId, args.designMode); break;
    case 'architect_design_mode_advance': result = architect.designModeAdvance(args.sessionId); break;
    case 'architect_design_mode_accept': result = architect.designModeAccept(args.sessionId); break;
    case 'architect_profiles': result = architect.profiles(); break;
    case 'architect_set_lead_guidance': result = architect.setLeadGuidance(args.guidance); break;
    case 'architect_save_profile': result = architect.saveProfile(args.id, args.name, args.setup); break;
    case 'architect_delete_profile': result = architect.deleteProfile(args.id); break;
    // As architect_start: a board Start (`fromTask`) is unattended; otherwise as send_origin.
    case 'architect_start': previewRunOrigins.set(String(args.sessionId), args.fromTask === true || previewSendUnattended(String(args.sessionId), args)); architect.start(args.sessionId, args.text, args.imageIds); break;
    case 'architect_control': result = architect.control(args.sessionId, args.action); break;
    case 'architect_worker_messages': result = architect.workerMessages(args.sessionId, args.workerId, args.beforeId); break;
    case 'architect_team_messages': result = architect.teamMessages(args.sessionId, args.afterId, args.limit); break;
    case 'task_goal': {
      const task = codexTask(args.sessionId); const request = args.request ?? {};
      if (request.action === 'get') { result = task.goalState ?? null; break; }
      if (architect.get(task.id)) throw new Error('Goals and architect teams need separate tasks.');
      if (task.archived || task.taskStage === 'completed') throw new Error('Reopen this task before changing its goal.');
      if (!['set', 'pause', 'resume', 'clear'].includes(request.action)) throw new Error('Unknown goal action.');
      if (request.action !== 'set' && !task.goalState) throw new Error('This task has no goal yet.');
      const time = Math.floor(Date.now() / 1000);
      if (request.action === 'set') {
        if (typeof request.objective !== 'string' || !request.objective.trim() || new TextEncoder().encode(request.objective).length > 32768 || request.tokenBudget != null && (!Number.isSafeInteger(request.tokenBudget) || request.tokenBudget < 1)) throw new Error('Enter an objective and an optional positive whole token budget.');
        const starting = !task.goalState;
        task.resumeId ??= 'preview-goal-' + task.id;
        task.goalState = { threadId: task.resumeId, objective: request.objective.trim(), tokenBudget: request.tokenBudget ?? null, status: 'active', tokensUsed: task.goalState?.tokensUsed ?? 0, timeUsedSeconds: task.goalState?.timeUsedSeconds ?? 0, createdAt: task.goalState?.createdAt ?? time, updatedAt: time } satisfies GoalState;
        if (starting) task.lastPromptAt = Date.now();
        if (starting) (messages[task.id] ??= []).push({ id: ++id, sessionId: task.id, role: 'user', content: request.objective.trim(), createdAt: Date.now() });
        // As turn_origin::goal_origin: only the window's `attended: true` Set is attended.
        previewRunOrigins.set(task.id, args.attended !== true);
        emitGoal(task); runPreviewGoal(task);
      } else if (request.action === 'resume') {
        task.goalState!.status = 'active'; task.goalState!.updatedAt = time; emitGoal(task); runPreviewGoal(task);
      } else {
        window.clearTimeout(timers.get(task.id)); timers.delete(task.id);
        if (request.action === 'clear') task.goalState = null;
        else { task.goalState!.status = 'paused'; task.goalState!.updatedAt = time; }
        task.status = 'idle'; emitGoal(task); agent({ sessionId: task.id, kind: 'done', text: '' });
      }
      task.updatedAt = Date.now(); result = task.goalState; break;
    }
    case 'codex_command': result = commandPanel(codexTask(args.sessionId), args.request ?? {}); break;
    case 'codex_jobs': codexTask(args.sessionId); if (args.stopId) throw new Error('This sample task has no background jobs.'); result = { kind: 'jobs', jobs: [], notes: ['Browser preview · no commands are running.'] }; break;
    case 'set_task_preference': {
      const request = args.request ?? {};
      if (request.action === 'speed') {
        // Mirrors native: the tier must be one the task's model lists.
        const task = session(args.sessionId), tiers = catalogs[task.provider]?.find(model => model.id === task.model)?.speedTiers ?? [];
        if (request.tier !== null && !tiers.some(tier => tier.id === request.tier)) throw new Error('This speed is not available for this model.');
        task.codexSettings = { ...task.codexSettings, serviceTier: request.tier };
        task.updatedAt = Date.now(); result = task; break;
      }
      const task = codexTask(args.sessionId);
      if (!['plan', 'fast'].includes(request.action) || typeof request.enabled !== 'boolean') throw new Error('Choose a valid task preference.');
      task.codexSettings ??= {};
      if (request.action === 'plan') task.codexSettings.collaborationMode = { mode: request.enabled ? 'plan' : 'default' };
      else task.codexSettings.serviceTier = request.enabled ? 'fast' : null;
      task.updatedAt = Date.now(); result = task; break;
    }
    case 'get_message_content': {
      const task = session(args.sessionId);
      const message = messages[task.id]?.find(message => message.id === args.messageId && ['user', 'assistant'].includes(message.role));
      if (!message) throw new Error('This saved message does not belong to the source task.');
      result = message.content; break;
    }
    case 'fork_session_at_message': {
      const source = session(args.sessionId), history = messages[source.id] ?? [];
      const boundary = history.findIndex(message => message.id === args.messageId);
      if (!Number.isSafeInteger(args.messageId) || args.messageId <= 0 || boundary < 0 || !['user', 'assistant'].includes(history[boundary].role)) throw new Error('Choose a saved user message or assistant response to fork.');
      const boundaryProvider = historicalProvider(history[boundary], history, source.provider);
      const created: Session = { ...structuredClone(source), id: crypto.randomUUID(), pinned: false, sidebarOrder: null, title: [...source.title].slice(0, 193).join('') + ' (fork)', resumeId: null, status: 'idle', archived: false, goalState: null, contextUsage: null, taskStage: 'in_progress', completedAt: null, lastResponseAt: null, lastPromptAt: null, createdAt: Date.now(), updatedAt: Date.now() };
      const copied: Message[] = history.slice(0, boundary + (args.exclusive ? 0 : 1)).filter(message => !['internal', 'changes'].includes(message.role)).map(message => {
        let content = message.content;
        if (message.role === 'tool') {
          try {
            const tool = JSON.parse(content);
            if (tool.type === 'tool_activity' && tool.version === 1) {
              tool.id = 'fork:' + crypto.randomUUID();
              if (['running', 'waiting'].includes(tool.status)) { tool.status = 'failed'; tool.output = (tool.output ?? '') + '\n[This tool was still running when the conversation was forked.]'; }
              content = JSON.stringify(tool);
            }
          } catch { /* Legacy plain text tool output. */ }
        }
        return { id: ++id, sessionId: created.id, role: message.role, content, createdAt: message.createdAt, coordinationKind: message.coordinationKind };
      });
      if (boundaryProvider !== source.provider) copied.push({ id: ++id, sessionId: created.id, role: 'handoff', content: JSON.stringify({ fromProvider: boundaryProvider, toProvider: source.provider, summary: 'Forked conversation. Earlier responses keep their original harness. The next message carries the saved conversation into the currently selected harness.' }), createdAt: Date.now() });
      created.taskDescription = copied.find(message => message.role === 'user')?.content ?? '';
      sessions.unshift(created); messages[created.id] = copied; result = created; break;
    }
    case 'fork_codex_task': {
      const source = codexTask(args.sessionId); assertIdle(source);
      if (args.remoteId) {
        const previous = sessions.find(s => s.provider === 'codex' && s.projectId === source.projectId && s.resumeId === args.remoteId);
        if (previous) { result = previous; break; }
        if (args.remoteId !== 'preview-remote-conversation') throw new Error('That conversation is not available in this project.');
      } else if (!source.resumeId) throw new Error('Start the conversation before forking it.');
      const created: Session = { ...source, id: crypto.randomUUID(), pinned: false, sidebarOrder: null, title: args.remoteId ? 'Review project architecture' : source.title + ' (fork)', resumeId: args.remoteId ?? crypto.randomUUID(), status: 'idle', archived: false, goalState: null, taskStage: 'in_progress', createdAt: Date.now(), updatedAt: Date.now() };
      sessions.unshift(created); messages[created.id] = args.remoteId ? [{ id: ++id, sessionId: created.id, role: 'assistant', content: 'This is a sample imported conversation. No remote data was read.', createdAt: Date.now() }] : (messages[source.id] ?? []).map(message => ({ ...message, id: ++id, sessionId: created.id })); result = created; break;
    }
    case 'archive_codex_task': { const task = codexTask(args.sessionId); assertIdle(task); task.archived = true; task.updatedAt = Date.now(); sealPreviewCold(task.id); break; }
    case 'export_task': { const task = session(args.sessionId); result = `# ${task.title}\n\n` + (messages[task.id] ?? []).map(message => `## ${message.role}\n\n${message.content}\n\n`).join(''); break; }
    case 'export_debug_bundle': {
      const task = session(args.sessionId), note = String(args.note ?? '').trim();
      result = `# Debug: ${task.title}\n\n- Session: ${task.id}\n- Messages: ${(messages[task.id] ?? []).length}\n- Provider: ${task.provider}\n- Note: ${note || '(none)'}\n- Tool output: ${args.includeOutput ? 'included' : 'omitted'}\n- Changed files: ${args.includeChanges ? 'included' : 'omitted'}\n`;
      break;
    }
    case 'save_debug_bundle': { session(args.sessionId); result = undefined; break; }
    // Rows as `list_subagents` sends them: no tools and a short preview; the full one is `get_subagent`.
    case 'list_subagents': return [...(mirrorSubagents.get(String(args.sessionId))?.values() ?? [])].map(saved => { const { tools, ...row } = saved as { prompt?: string; response?: string; tools?: unknown[] }; return { ...row, prompt: String(row.prompt ?? '').slice(0, 1025), response: String(row.response ?? '').slice(0, 1025), toolCount: tools?.length ?? 0 }; }) as T;
    case 'get_subagent': return structuredClone(mirrorSubagents.get(String(args.sessionId))?.get(String(args.agentId)) ?? null) as T;
    case 'remote_team': return structuredClone(mirrorTeams.get(String(args.sessionId)) ?? null) as T;
    case 'remote_worker_messages': {
      // Pages of 40 back from the tail, as `worker_pages` in remote/mirror.rs joins the host's.
      const all = mirrorWorkerMessages.get(String(args.workerId)) ?? [], before = all.filter(message => !args.beforeId || message.id < args.beforeId);
      ((window as any).__remoteWorkerPages ??= []).push(args.beforeId ?? null);
      return { messages: structuredClone(before.slice(-40)), hasOlder: before.length > 40 } as T;
    }
    case 'list_local_servers': result = [{ port: 3000, process: 'node', url: 'http://localhost:3000' }, { port: 5173, process: 'vite', url: 'http://localhost:5173' }]; break;
    case 'browser_open': {
      const url = new URL(args.url); if (!['http:', 'https:'].includes(url.protocol)) throw new Error('Use an HTTP or HTTPS address.');
      browserHistory = browserHistory.slice(0, browserIndex + 1); browserHistory.push(url.href); browserIndex++;
      browserDocumentGeneration++;
      browserTaskId = args.taskId ?? null;
      browserState = { ...browserState, url: url.href, title: 'Sample app', loading: false, picking: false }; browserChanged(); result = { ...browserState }; break;
    }
    case 'browser_import_cookies': result = { supported: true, imported: 2, browsers: [{ name: 'Chrome', imported: 2, error: null }] }; break;
    case 'browser_cookie_import_remote': result = Boolean(args.enabled); break;
    case 'browser_action': {
      const previous = browserIndex;
      if (args.action === 'back' && browserIndex > 0) browserIndex--;
      else if (args.action === 'forward' && browserIndex < browserHistory.length - 1) browserIndex++;
      if (previous !== browserIndex || (args.action === 'reload' && browserIndex >= 0)) browserDocumentGeneration++;
      browserState.url = browserHistory[browserIndex] ?? ''; browserState.picking = false; browserChanged(); break;
    }
    case 'browser_pick': browserState.picking = Boolean(args.enabled); browserChanged(); break;
    case 'browser_bounds': break;
    case 'browser_close': browserDocumentGeneration++; browserTaskId = null; browserHistory = []; browserIndex = -1; browserState = { url: '', title: '', loading: false, canGoBack: false, canGoForward: false, picking: false }; browserChanged(); break;
    case 'browser_capture': result = { id: crypto.randomUUID(), name: 'Sample screenshot', path: '/sample/browser-capture.png', mimeType: 'image/png', url: browserState.url, title: browserState.title, width: 1280, height: 800, dataUrl: 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==' }; break;
    // Like the native rowid: projects are pushed in the order they were added.
    case 'list_projects': result = listedProjects(); break;
    case 'list_sessions': result = listedSessions(); break;
    case 'set_resume_at_reset': {
      const s = session(args.sessionId);
      if (args.enabled && !(s.limitedAt && s.limitedUntil)) throw new Error('This task has no usage limit with a known reset time.');
      s.resumeAtReset = Boolean(args.enabled) && Boolean(s.limitedAt); result = s; break;
    }
    case 'tray_seen': result = null; break;
    // Startup and first-word hints for the native side (pre-warming Claude, batching off-screen threads): no-ops here,
    // recorded so tests can see them.
    case 'prewarm_claude':
      (previewHints.prewarm ??= []).push(args.sessionId);
      (previewHints.prewarmRequests ??= []).push({ sessionId: args.sessionId, seq: args.seq, reason: args.reason });
      // Native returns null for a Low Power Mode dwell refusal (tests: `window.__previewHints.lowPower = true`).
      if (previewHints.lowPower && args.reason === 'dwell') { result = null; break; }
      result = previewHints.prewarmRemainingMs ?? 15_000;
      break;
    case 'cancel_prewarm':
      previewHints.cancelled = (previewHints.cancelled ?? 0) + 1;
      (previewHints.prewarmCancellations ??= []).push({ sessionId: args.sessionId, seq: args.seq });
      result = null;
      break;
    case 'set_visible_session':
      previewHints.visible = typeof args.sessionId === 'string' ? args.sessionId : null;
      previewHints.visibleGeneration = typeof args.generation === 'number' ? args.generation : undefined;
      previewHints.visibleSecondary = typeof args.secondarySessionId === 'string' ? args.secondarySessionId : null;
      previewHints.visibleExtras = Array.isArray(args.extraSessionIds) ? args.extraSessionIds.filter((id): id is string => typeof id === 'string') : [];
      previewHints.visibleViewerId = typeof args.viewerId === 'string' ? args.viewerId : null;
      result = null;
      break;
    case 'clear_usage_limit': {
      const s = session(args.sessionId);
      s.limitedAt = null; s.limitedUntil = null; s.resumeAtReset = false;
      if (previewQueueHolds.get(s.id) === 'limited') {
        previewQueueHolds.set(s.id, 'reset');
        emit('queue-changed', { sessionId: s.id, held: true, reason: 'reset', holdSeq: ++previewHoldSeq });
      }
      result = null; break;
    }
    case 'queue_holds': result = Object.fromEntries(previewQueueHolds); break;
    case 'set_queue_hold': {
      const { sessionId } = args, held = Boolean(args.held), reason = args.reason ?? 'stopped';
      if (held) previewQueueHolds.set(sessionId, reason);
      else previewQueueHolds.delete(sessionId);
      emit('queue-changed', { sessionId, held, holdSeq: ++previewHoldSeq, ...(held ? { reason } : {}) });
      break;
    }
    case 'queue_list': result = previewQueue().filter(entry => !args.sessionId || entry.sessionId === args.sessionId); break;
    case 'queue_add': {
      session(args.sessionId);
      const text = String(args.text ?? ''), list = Array.isArray(args.attachments) ? args.attachments : [];
      if (!text.trim() && !list.length) throw new Error('Write a message or add an attachment to queue.');
      const queue = previewQueue(), at = Date.now();
      const entry = { id: crypto.randomUUID(), sessionId: args.sessionId, position: Math.max(-1, ...queue.filter(e => e.sessionId === args.sessionId).map(e => e.position)) + 1, text, attachments: list, createdAt: at, updatedAt: at, unattended: previewSendUnattended(String(args.sessionId), { followUp: args.followUp, attended: args.attended }) };
      savePreviewQueue([...queue, entry]);
      emit('queue-changed', { sessionId: entry.sessionId });
      result = entry; break;
    }
    case 'queue_update': {
      const queue = previewQueue(), entry = queue.find(e => e.id === args.id);
      if (!entry) throw new Error('This queued message was already sent or removed.');
      Object.assign(entry, { text: String(args.text ?? ''), attachments: args.attachments ?? [], updatedAt: Date.now() });
      savePreviewQueue(queue);
      emit('queue-changed', { sessionId: entry.sessionId });
      result = entry; break;
    }
    case 'queue_remove': case 'queue_take_steered': {
      const queue = previewQueue(), entry = queue.find(e => e.id === args.id);
      savePreviewQueue(queue.filter(e => e.id !== args.id));
      if (entry) emit('queue-changed', { sessionId: entry.sessionId });
      result = null; break;
    }
    case 'queue_reorder': {
      const queue = previewQueue(), own = queue.filter(e => e.sessionId === args.sessionId);
      if ([...own.map(e => e.id)].sort().join() !== [...args.ids].sort().join()) throw new Error('The queue changed. Try reordering again.');
      (args.ids as string[]).forEach((id, position) => { queue.find(e => e.id === id)!.position = position; });
      savePreviewQueue(queue);
      emit('queue-changed', { sessionId: args.sessionId });
      result = previewQueue().filter(e => e.sessionId === args.sessionId); break;
    }
    case 'queue_take': {
      const queue = previewQueue(), entry = queue.find(e => e.id === args.id);
      if (!entry) throw new Error('This queued message was already sent or removed.');
      (entry.unattended ? previewTakenUnattended : previewTakenAttended).add(entry.id);
      savePreviewQueue(queue.filter(e => e.id !== args.id));
      emit('queue-changed', { sessionId: entry.sessionId });
      result = entry; break;
    }
    case 'queue_restore': {
      const queue = previewQueue(), entry = args.entry as PreviewQueued;
      if (queue.some(e => e.id === entry.id)) throw new Error('This message is already queued.');
      const position = Math.min(1, ...queue.filter(e => e.sessionId === entry.sessionId).map(e => e.position)) - 1;
      // Native ignores the webview's origin flag: only an entry taken attended goes back attended.
      previewTakenUnattended.delete(entry.id);
      const restored = { ...entry, position, updatedAt: Date.now(), unattended: !previewTakenAttended.delete(entry.id) };
      savePreviewQueue([...queue, restored]);
      emit('queue-changed', { sessionId: restored.sessionId });
      result = restored; break;
    }
    case 'steer_task': {
      const s = session(args.sessionId), w = window as any;
      if (!timers.has(s.id) && s.status !== 'running' && !previewBotBusy(s.id)) throw new Error('The agent is not running; the message stays queued.');
      if (w.__remoteRefuse && s.remoteDevice) throw new Error(w.__remoteRefuse);
      // As message_queue::steer_task: unattended text (a queued entry's recorded origin, else no `attended: true`) is
      // refused into a run with computer tools (test hook `__previewComputerRuns`: the task ids whose run has them).
      const entry = args.queueEntryId ? previewQueue().find(e => e.id === args.queueEntryId) : undefined;
      if (args.queueEntryId && !entry) throw new Error('This queued message was already sent or removed.');
      if (entry ? entry.unattended : args.attended !== true) {
        if ((w.__previewComputerRuns ?? []).includes(s.id)) throw new Error("Not delivered: this task can use computer tools, so unattended text can't be steered into it; use queue_message instead.");
      }
      if (w.__remoteSteerHold && s.remoteDevice) await new Promise<void>(resolve => { w.__remoteSteerRelease = () => { w.__remoteSteerHold = false; resolve(); }; });
      // Claude-family, Codex, Pi, Muse and Devin take it live; others hold it for the next turn of the same run.
      const text = String(args.text).trim(), steerId = `steer-${++id}`;
      const mode = ['claude', 'glm', 'mimo', 'alibaba', 'codex', 'pi', 'muse', 'devin'].includes(s.provider) ? 'live' : 'next-turn';
      const report = (status: string) => agent({ sessionId: s.id, kind: 'steer' as AgentEvent['kind'], text, data: { id: steerId, status, mode } });
      window.setTimeout(() => report('pending'));
      window.setTimeout(() => {
        // Test hook: a steer whose text mentions this fails, as when the process exits before taking it.
        // `__previewSteerSettle` ('requeued' | 'lost') settles it as native does an unattended steer: queued
        // again unattended (with queue-changed), or lost when the queue refused it.
        const settle = w.__previewSteerSettle as 'requeued' | 'lost' | undefined;
        if (text.includes('[steer-fails]') && settle) {
          if (settle === 'requeued') {
            const queue = previewQueue(), at = Date.now();
            savePreviewQueue([...queue, { id: crypto.randomUUID(), sessionId: s.id, position: Math.max(-1, ...queue.filter(e => e.sessionId === s.id).map(e => e.position)) + 1, text, attachments: [], createdAt: at, updatedAt: at, unattended: true }]);
          }
          // Native order: the queue changes first, then the settled steer event.
          if (settle === 'requeued') emit('queue-changed', { sessionId: s.id });
          agent({ sessionId: s.id, kind: 'steer' as AgentEvent['kind'], text, data: { id: steerId, status: 'failed', mode, [settle]: true } });
          return;
        }
        if (text.includes('[steer-fails]')) return report('failed');
        (messages[s.id] ??= []).push({ id: ++id, sessionId: s.id, role: 'user', content: text, createdAt: Date.now() });
        report('delivered');
        // A sample bot shown as working has no preview run to answer it, so it answers here.
        if (previewBotBusy(s.id)) agent({ sessionId: s.id, kind: 'text', text: 'Got it, I will fold that in. (browser preview)' });
      }, mode === 'live' ? 900 : 1500);
      result = { steered: true, id: steerId, mode }; break;
    }
    case 'list_importable_conversations': {
      const query = String(args.search ?? '').toLowerCase();
      const source = args.provider === 'zcode' ? 'zcode' : args.provider === 'codex' ? 'codex' : 'claude';
      const imported = (id: string) => sessions.find(task => task.provider === source && task.resumeId === id)?.id ?? null;
      const items = previewImportables[source].filter(item => !query || `${item.title} ${item.folder}`.toLowerCase().includes(query))
        .map(item => ({ ...item, importedTaskId: imported(item.id), unavailable: item.folder.startsWith('/missing') ? 'Its folder no longer exists on this computer.' : null }));
      const label = source === 'codex' ? 'Codex' : source === 'zcode' ? 'ZCode' : 'Claude Code';
      result = { items, cursor: null, note: items.length ? null : `No ${label} conversations were found on this computer.` }; break;
    }
    case 'import_conversations': {
      const source = args.provider === 'zcode' ? 'zcode' : args.provider === 'codex' ? 'codex' : 'claude';
      const imported: Session[] = [], existing: string[] = [], failed: { id: string; message: string }[] = [];
      for (const conversationId of args.ids as string[]) {
        const found = previewImportables[source].find(item => item.id === conversationId);
        const already = sessions.find(task => task.provider === source && task.resumeId === conversationId);
        if (already) { existing.push(already.id); continue; }
        if (!found || found.folder.startsWith('/missing')) { failed.push({ id: conversationId, message: 'Its folder no longer exists on this computer.' }); continue; }
        let project = projects.find(p => p.path === found.folder);
        if (!project) { project = { id: crypto.randomUUID(), name: found.folder.split('/').pop()!, path: found.folder }; projects.push(project); }
        const created = await invoke<Session>('create_session', { projectId: project.id, provider: source, model: found.model ?? args.model, mode: 'full' });
        const task = session(created.id);
        Object.assign(task, { resumeId: conversationId, title: found.title, taskStage: 'in_progress', createdAt: found.updatedAt - 600000, updatedAt: found.updatedAt, lastPromptAt: found.updatedAt - 600000, lastResponseAt: found.updatedAt });
        messages[task.id] = [{ id: ++id, sessionId: task.id, role: 'user', content: `Imported: ${found.title}`, createdAt: found.updatedAt - 600000 }, { id: ++id, sessionId: task.id, role: 'assistant', content: 'This conversation was imported into PandaCode.', createdAt: found.updatedAt }];
        imported.push(taskSummary(task));
      }
      if (imported.length) emit('sessions-changed', undefined);
      result = { imported, existing, failed }; break;
    }
    case 'discard_draft': {
      const task = sessions.find(item => item.id === args.sessionId);
      if (!task) { result = false; break; }
      settleDraft(task);
      if (!task.draft || (messages[task.id] ?? []).length) { result = false; break; }
      sessions = sessions.filter(item => item.id !== task.id); delete messages[task.id]; architect.remove([task.id]);
      result = true; break;
    }
    case 'pin_session': {
      const task = session(args.sessionId);
      if (typeof args.pinned !== 'boolean') throw new Error('Choose whether to pin this task.');
      saveThreadOrder(sessions.map(item => ({ ...threadOrder(item), ...(item.id === task.id ? { pinned: args.pinned } : {}) })));
      emit('sessions-changed', undefined);
      result = task; break;
    }
    case 'reorder_sessions': {
      const ids: unknown = args.sessionIds;
      if (!Array.isArray(ids) || !ids.length || ids.length > 500 || ids.some(id => typeof id !== 'string') || new Set(ids).size !== ids.length) throw new Error('Choose between 1 and 500 different tasks to reorder.');
      const tasks = ids.map(id => session(id));
      if (tasks.some(task => Boolean(task.pinned) !== Boolean(tasks[0].pinned))) throw new Error('Reorder tasks within the same group.');
      const selected = new Set(ids), order = [...sessions].sort(compareThreadOrder);
      let index = 0;
      const reordered = order.map(task => selected.has(task.id) ? tasks[index++] : task);
      saveThreadOrder(reordered.map((task, sidebarOrder) => ({ ...threadOrder(task), sidebarOrder })));
      emit('sessions-changed', undefined);
      result = reordered.map(taskSummary); break;
    }
    case 'get_task': result = settleDraft(session(args.sessionId)); break;
    case 'list_providers': result = args.deviceId ? remoteProviders() : listPreviewProviders(Boolean(args.force)); break;
    case 'provider_check_connection': result = { installed: true, acpReady: true, sessionReady: true, state: 'ready', message: 'Sample connection check. No prompt sent.' }; break;
    case 'list_slash_commands': result = slashCatalog(session(args.sessionId).provider); break;
    case 'resolve_slash_command': result = resolveSlash(session(args.sessionId).provider, String(args.text)); break;
    case 'list_agent_integrations': result = { servers: [{ name: 'Preview documentation', description: 'Sample MCP integration', status: 'ready', authStatus: 'not required', tools: [{ name: 'search_docs', description: 'Search sample documentation.' }] }], skills: [{ name: 'Project guidelines', description: 'Sample skill', status: 'enabled' }], apps: [], warnings: [] }; break;
    case 'list_app_tools': result = [{ name: 'pandacode_list_tasks', description: 'List project tasks.' }, { name: 'pandacode_code_search', description: 'Search the checkout with the local codedb index.' }, { name: 'pandacode_open_browser', description: 'Open a URL in the app browser.' }]; break;
    case 'run_turn_checks': result = { checked: false, reason: 'Browser preview has no project checks.' }; break;
    case 'agent_ui_request_active': result = true; break;
    case 'resolve_agent_ui_action': break;
    case 'open_external_url': { const url = new URL(args.url); if (!['http:', 'https:'].includes(url.protocol)) throw new Error('Use an HTTP or HTTPS URL.'); window.open(url.href, '_blank', 'noopener,noreferrer'); break; }
    case 'open_support': window.open('https://github.com/aicodeking/pandacode/issues', '_blank', 'noopener,noreferrer'); break;
    case 'local_sign_app': break;
    case 'app_update_install_supported': result = true; break;
    case 'support_details': result = { version: 'Preview', platform: 'Browser preview', architecture: 'Not reported' }; break;
    case 'browser_inspect':
      if ((args.expectedDocumentGeneration != null || args.expectedTaskId != null)
        && (args.expectedDocumentGeneration == null || args.expectedTaskId == null || args.expectedUrl == null || args.requestId == null)) {
        throw new Error('Browser action is missing its approved page, document, task or request.');
      }
      if (args.requestId != null && !await invoke<boolean>('agent_ui_request_active', { requestId: args.requestId })) {
        throw new Error('The browser action request is no longer active.');
      }
      if (args.expectedUrl != null && args.expectedUrl !== browserState.url) throw new Error('The browser URL changed before the action could run.');
      if (args.expectedDocumentGeneration != null && args.expectedDocumentGeneration !== browserDocumentGeneration) {
        throw new Error('The browser document changed before the action could run.');
      }
      if (args.expectedTaskId != null && args.expectedTaskId !== browserTaskId) throw new Error('The browser page is no longer open for the approved task.');
      result = args.action === 'read'
        ? { url: browserState.url, title: browserState.title, text: 'Browser preview sample page', elements: [], documentGeneration: browserDocumentGeneration }
        : { dispatched: true };
      break;
    case 'take_pending_deep_link': result = null; break;
    case 'list_provider_models': result = args.deviceId ? remoteCatalog(args.provider as ProviderId) : args.provider === 'opencode' ? previewOpenCodeChoices() : catalogs[args.provider as ProviderId] ?? []; break;
    case 'list_opencode_models': result = {models: openCodePreviewModels, selectedModelIds: previewOpenCodeSelection(), error: null}; break;
    case 'save_opencode_models': {
      if (!Array.isArray(args.modelIds) || args.modelIds.length > 100 || args.modelIds.some((id: unknown) => typeof id !== 'string' || !id.includes('/') || id.length > 200)) throw new Error('Choose valid OpenCode models.');
      result = [...new Set(args.modelIds)];
      localStorage.setItem(openCodePreviewKey, JSON.stringify(result));
      emit('provider-models-changed', {provider:'opencode'});
      window.dispatchEvent(new Event('pandacode-preview-models-changed'));
      break;
    }
    case 'add_project': { const p = { id: crypto.randomUUID(), name: args.path.split('/').pop() || 'Project', path: args.path }; projects.push(p); result = p; break; }
    case 'remove_project': architect.remove(sessions.filter(s => s.projectId === args.projectId).map(s => s.id)); projects = projects.filter(p => p.id !== args.projectId); previewFolders.delete(args.projectId); break;
    case 'rename_project': {
      const project = projects.find(p => p.id === args.projectId);
      if (!project) throw new Error('Project not found.');
      project.displayName = normalizeProjectDisplayName(String(args.name ?? '')) ?? undefined;
      result = { ...project, addedOrder: projects.indexOf(project) + 1 };
      break;
    }
    case 'relink_project': {
      const project = projects.find(p => p.id === args.projectId);
      if (!project) throw new Error('Project not found.');
      project.path = String(args.path ?? '');
      // The located folder reads again, like the real relink.
      (window as any).__filesFail = false;
      result = { ...project, addedOrder: projects.indexOf(project) + 1 }; break;
    }
    case 'project_folders': result = foldersOut(args.projectId); break;
    case 'add_project_folder': {
      const folders = foldersFor(args.projectId);
      const path = String(args.path ?? '').replace(/\/+$/, '');
      if (!path.startsWith('/')) throw new Error('Choose a folder.');
      if (folders.some(f => f.path === path) || [...previewFolders.values()].flat().some(f => f.path === path)) throw new Error('Folder already belongs to a project.');
      folders.push({ path, position: Math.max(-1, ...folders.map(f => f.position)) + 1, isPrimary: false });
      result = foldersOut(args.projectId); break;
    }
    case 'remove_project_folder': {
      const folders = foldersFor(args.projectId);
      if (folders.length <= 1) throw new Error('A project keeps at least one folder.');
      const path = String(args.path ?? '').replace(/\/+$/, ''), at = folders.findIndex(f => f.path === path);
      if (at < 0) throw new Error('Folder not found.');
      const [removed] = folders.splice(at, 1);
      if (removed.isPrimary) {
        const next = folders.reduce((a, b) => a.position <= b.position ? a : b);
        next.isPrimary = true;
        const project = projects.find(p => p.id === args.projectId);
        if (project) project.path = next.path;
      }
      result = foldersOut(args.projectId); break;
    }
    case 'set_primary_folder': {
      const folders = foldersFor(args.projectId);
      const folder = folders.find(f => f.path === String(args.path ?? '').replace(/\/+$/, ''));
      if (!folder) throw new Error('Folder not found.');
      if (!folder.isPrimary) {
        for (const f of folders) f.isPrimary = f === folder;
        const project = projects.find(p => p.id === args.projectId);
        if (project) project.path = folder.path;
      }
      result = foldersOut(args.projectId); break;
    }
    case 'workspace_folders': {
      const s = args.sessionId ? session(args.sessionId) : null;
      result = foldersOut(args.projectId).map(folder => ({
        path: folder.isPrimary && s?.worktreePath ? s.worktreePath : folder.path,
        label: folderLabel(folder.path),
        isPrimary: folder.isPrimary,
        worktree: folder.isPrimary ? s?.worktreePath ?? null : null,
        branch: folder.isPrimary ? s?.worktreeBranch ?? null : null,
      }));
      break;
    }
    case 'delete_session': {
      const task = session(args.sessionId); assertIdle(task);
      if (architect.isActive(task.id)) throw new Error('Stop the team before deleting this task.');
      if (task.goalState?.status === 'active') throw new Error('Pause the goal before deleting this task.');
      const deletedSessionIds = [...new Set([task.id, ...(architect.get(task.id)?.workers.map(worker => worker.sessionId) ?? [])])];
      for (const id of deletedSessionIds) { const worker = sessions.find(task => task.id === id); if (worker) assertIdle(worker); }
      architect.remove(deletedSessionIds);
      turnChanges.remove(deletedSessionIds);
      sessions = sessions.filter(task => !deletedSessionIds.includes(task.id));
      saveThreadOrder(sessions.map(threadOrder));
      for (const id of deletedSessionIds) { delete messages[id]; previewQueueHolds.delete(id); coldSummaries.delete(id); }
      emit('sessions-deleted', { sessionIds: deletedSessionIds }); emit('sessions-changed', undefined);
      result = { deletedSessionIds }; break;
    }
    case 'create_session': { const { team, mainSessionId: _mainSessionId, effort, ...fields } = args; const s: Session = { id: crypto.randomUUID(), ...fields, pinned: false, sidebarOrder: null, draft: Boolean(args.draft), mode: args.mode ?? 'full', title: 'New conversation', status: 'idle', createdAt: Date.now(), updatedAt: Date.now(), archived: false, worktreePath: null, resumeId: null, lastResponseAt: null, lastPromptAt: null, reasoningEffort: typeof effort === 'string' && effort ? effort : null, contextUsage: null, taskStage: 'pending', taskDescription: '', completedAt: null } as Session; sessions.unshift(s); messages[s.id] = []; if (team !== false) architect.inherit(s.id); result = s; break; }
    case 'chat_create': {
      result = await createPreviewChat(args);
      emit('sessions-changed', undefined); break; // As chat_create does natively, before it returns.
    }
    case 'chat_cleanup': {
      const chat = projects.some(p => p.id === args.projectId && p.path.includes('/PandaCode Chats/')) && !sessions.some(s => s.projectId === args.projectId);
      if (chat) projects = projects.filter(p => p.id !== args.projectId);
      result = chat; break;
    }
    case 'create_board_task': {
      const details = taskDetails(args.title, args.description);
      if (!projects.some(p => p.id === args.projectId)) throw new Error('Project not found.');
      if (!providers.some(p => p.id === args.provider) || typeof args.model !== 'string' || args.model.length > 200) throw new Error('Invalid harness or model.');
      if (!['ask', 'auto', 'plan', 'full'].includes(args.mode)) throw new Error('Unknown permission mode.');
      const s = await invoke<Session>('create_session', { projectId: args.projectId, provider: args.provider, model: args.model, mode: args.mode });
      Object.assign(session(s.id), details);
      result = session(s.id); break;
    }
    case 'update_task_details': {
      const s = session(args.sessionId); assertIdle(s);
      if (s.archived) throw new Error('Restore this task before editing it.');
      Object.assign(s, taskDetails(args.title, args.description), { updatedAt: Date.now() }); result = s; break;
    }
    case 'set_task_stage': {
      const s = session(args.sessionId); assertIdle(s);
      if (s.archived) throw new Error('Restore this task before changing its stage.');
      const stage = args.stage as TaskStage;
      // Like the native store: work in progress only by undoing the completion of a stopped run.
      const undoing = s.taskStage === 'completed' && ['error', 'interrupted'].includes(s.status);
      if (!['pending', 'review', 'completed'].includes(stage) && !(stage === 'in_progress' && undoing)) throw new Error('Start the task to move it to work in progress.');
      s.completedAt = stage === 'completed' ? s.completedAt ?? Date.now() : null;
      s.taskStage = stage; s.updatedAt = Date.now();
      // Like native: completing seals the cold summary, any other stage retires it.
      if (stage === 'completed') sealPreviewCold(s.id); else coldSummaries.delete(s.id);
      result = s; break;
    }
    case 'start_task': {
      const s = session(args.sessionId);
      await invoke('send_message', { sessionId: s.id, text: s.taskDescription?.trim() || s.title }); break;
    }
    case 'update_session': {
      const s = session(args.sessionId);
      const locked = isPreviewInstallChat(s.id);
      if (locked && args.mode != null && args.mode !== 'ask') throw new Error(PANDAOS_INSTALL_MODE_LOCKED);
      if (args.archived === false && s.archived && s.taskStage === 'completed') s.completedAt = Date.now();
      const fields = Object.entries(args).filter(([key]) => key !== 'sessionId'
        && (!locked || (args[key] != null && ['title', 'archived', 'model', 'mode'].includes(key))));
      Object.assign(s, Object.fromEntries(fields), { updatedAt: Date.now() });
      if (args.archived === true) sealPreviewCold(s.id);
      else if (args.archived === false) coldSummaries.delete(s.id);
      break;
    }
    case 'set_reasoning_effort': {
      const s = session(args.sessionId);
      if (s.status === 'running' || s.status === 'waiting' || timers.has(s.id)) throw new Error('Stop the agent before changing reasoning effort.');
      const effort = args.reasoningEffort ?? null;
      const team = architect.get(s.id);
      if (team && (team.round > 0 || team.workers.length) && effort !== (s.reasoningEffort ?? null)) throw new Error('This run keeps its architect model and reasoning effort. Start a new task to change them.');
      const supported = catalogs[s.provider].find(model => model.id === (s.model || 'default'))?.reasoningEfforts ?? [];
      if (effort !== null && !supported.some(option => option.id === effort)) throw new Error('This model does not support that reasoning effort.');
      s.reasoningEffort = effort; s.updatedAt = Date.now(); result = s; break;
    }
    case 'configure_session': {
      const s = session(args.sessionId);
      if (!providers.some(p => p.id === args.provider) || typeof args.model !== 'string' || args.model.length > 200) throw new Error('Invalid harness or model.');
      if (isPreviewInstallChat(s.id)) requirePreviewInstallHarness(args.provider);
      const projectId = args.projectId ?? s.projectId;
      if (!projects.some(p => p.id === projectId)) throw new Error('Project not found.');
      if (s.worktreePath && projectId !== s.projectId) throw new Error('A worktree task must stay in its original project.');
      if (s.status === 'running' || s.status === 'waiting' || timers.has(s.id)) throw new Error('Stop the agent before changing its project, harness, or model.');
      const team = architect.get(s.id);
      if (team && (team.round > 0 || team.workers.length) && (args.provider !== s.provider || args.model !== s.model)) throw new Error('This run keeps its architect model. Start a new task to change it.');
      if (projectId !== s.projectId && (s.resumeId !== null || messages[s.id]?.length)) throw new Error('Start a new task to change its project or harness after a conversation has started.');
      if (args.provider !== s.provider || (args.model || 'default') !== (s.model || 'default')) { s.reasoningEffort = null; s.contextUsage = null; }
      if (args.provider !== s.provider) {
        if (s.resumeId || messages[s.id]?.some(message => ['user', 'assistant', 'coordination'].includes(message.role))) (messages[s.id] ??= []).push({ id: ++id, sessionId: s.id, role: 'handoff', content: JSON.stringify({ fromProvider: s.provider, toProvider: args.provider, summary: 'Switched harness. The next message includes up to 200 recent conversation entries (64 KiB). Files and project stay in place. Older text may be shortened; private reasoning, native tool state, and image contents are not transferred. Reattach images if needed.' }), createdAt: Date.now() });
        s.resumeId = null; s.goalState = null; s.codexSettings = null;
      }
      s.projectId = projectId; s.provider = args.provider; s.model = args.model; s.updatedAt = Date.now(); result = s; break;
    }
    case 'dismiss_error_messages': {
      const ids: unknown = args.ids;
      if (!Array.isArray(ids) || ids.length > DISMISS_BATCH || ids.some(id => !Number.isInteger(id))) throw new Error(`Dismiss at most ${DISMISS_BATCH} errors at a time.`);
      const wanted = new Set<number>(ids), list = messages[session(args.sessionId).id] ?? [];
      const kept = list.filter(message => !(message.role === 'error' && wanted.has(message.id)));
      messages[args.sessionId] = kept; result = list.length - kept.length; break;
    }
    // One read for a thread's open (lib.rs open_thread): its tail page (OPEN_PAGE_LIMIT rows within OPEN_PAGE_MAX_BYTES
    // unless asked otherwise), task and team. Built from the three reads it replaces, so a spec that patches one of them
    // (a held or failing get_messages) holds or fails this read the same way.
    case 'open_thread': {
      const rawLimit = args.limit == null ? OPEN_PAGE_LIMIT : Number(args.limit);
      const limit = Math.min(PAGE_LIMIT, Math.max(1, Number.isFinite(rawLimit) ? Math.trunc(rawLimit) : OPEN_PAGE_LIMIT));
      const rawMaxBytes = args.maxBytes == null ? OPEN_PAGE_MAX_BYTES : Number(args.maxBytes);
      const maxBytes = Math.min(PAGE_MAX_BYTES, Math.max(MIN_PAGE_MAX_BYTES, Number.isFinite(rawMaxBytes) ? Math.trunc(rawMaxBytes) : OPEN_PAGE_MAX_BYTES));
      const [page, task, team] = await Promise.all([
        invoke<MessagePage>('get_messages', { sessionId: args.sessionId }),
        invoke<Session>('get_task', { sessionId: args.sessionId }),
        invoke<unknown>('architect_get', { sessionId: args.sessionId }),
      ]);
      const paged: Message[] = [];
      let start = page.messages.length, bytes = 0;
      while (start > 0 && page.messages.length - start < limit) {
        const raw = page.messages[start - 1];
        const message = raw;
        const metadataBytes = message.turnChanges ? previewEncoder.encode(JSON.stringify(message.turnChanges)).length : 0;
        const size = previewEncoder.encode(message.content).length + metadataBytes;
        if (paged.length > 0 && bytes + size > maxBytes) break;
        bytes += size;
        paged.push(message);
        start--;
      }
      paged.reverse();
      const { liveText, liveMsgSeq, liveOffset, journalWatermark } = page;
      result = { page: { messages: paged, hasOlder: page.hasOlder || start > 0 }, task: taskSummary(task), architect: team ?? null, liveText, liveMsgSeq, liveOffset, ...(journalWatermark ? { journalWatermark } : {}) };
      break;
    }
    case 'native_boot_read': result = null; break;
    case 'native_boot_commit': result = true; break;
    // Everything the first paint needs in one read (lib.rs bootstrap_state): the lists, every queue and, for the thread
    // asked for (or, when it is gone, the newest unarchived thread of a listed project), open_thread. Built from the reads
    // it replaces, so a spec that holds one of them holds this read too; each runs at once (up to a spec's own hold), so
    // the lists are read together, as under the native store lock.
    case 'bootstrap_state': {
      const [projectList, sessionList, queues] = await Promise.all([
        invoke<Project[]>('list_projects', {}), invoke<Session[]>('list_sessions', {}), invoke<unknown[]>('queue_list', {}),
      ]);
      const wanted = typeof args.initialSessionId === 'string' && args.initialSessionId ? args.initialSessionId : undefined;
      const task = wanted ? sessionList.find(item => item.id === wanted) ?? sessionList.find(item => !item.archived && projectList.some(project => project.id === item.projectId)) : undefined;
      const rawLimit = args.messageLimit == null ? OPEN_PAGE_LIMIT : Number(args.messageLimit);
      const boundedLimit = Math.min(PAGE_LIMIT, Math.max(1, Number.isFinite(rawLimit) ? Math.trunc(rawLimit) : OPEN_PAGE_LIMIT));
      const messageLimit = task && boundedLimit === OPEN_PAGE_LIMIT && isBotProject(projectList, task.projectId) ? PAGE_LIMIT : args.messageLimit;
      // A thread that cannot be read leaves the lists usable: the window opens it the usual way.
      const activeThread = task ? await invoke<{ task: Session }>('open_thread', { sessionId: task.id, limit: messageLimit, maxBytes: args.messageMaxBytes }).catch(() => null) : null;
      result = { projects: projectList, sessions: sessionList, queues, activeSessionId: activeThread?.task.id ?? null, activeThread };
      break;
    }
    case 'get_messages': {
      const synced = mirrorSynced.get(args.sessionId);
      const history = (messages[args.sessionId] ?? []).filter(message => synced == null || message.id <= synced);
      const current = session(args.sessionId).provider;
      const eligible = history.filter(m => args.beforeId == null || m.id < args.beforeId);
      // Keep full fixture bodies so cache-eviction specs can exercise the 1 MiB HTML and 2 MiB Find budgets.
      const paged = eligible.slice(-PAGE_LIMIT).map(message => message.role === 'assistant'
        ? { ...message, authorProvider: historicalProvider(message, history, current) }
        : message
      );
      const journalWatermark = previewJournalWatermark(args.sessionId, args.beforeId);
      result = { messages: paged, hasOlder: eligible.length > PAGE_LIMIT, ...(journalWatermark ? { journalWatermark } : {}) } satisfies MessagePage;
      break;
    }
    case 'send_message': {
      if (resolveSlash(session(args.sessionId).provider, String(args.text)).action) throw new Error('This command opens a PandaCode control.');
      const s = session(args.sessionId), w = window as any; assertIdle(s);
      if (isPreviewInstallChat(s.id)) {
        if (s.mode !== 'ask') throw new Error(PANDAOS_INSTALL_MODE_LOCKED);
        requirePreviewInstallHarness(s.provider);
      }
      // Tests: `__previewSendFails` sends are rejected before anything is saved.
      if (w.__previewSendFails > 0) { w.__previewSendFails -= 1; throw new Error('The agent could not start.'); }
      if (w.__remoteRefuse && s.remoteDevice) throw new Error(w.__remoteRefuse);
      if (w.__remoteSendHold && s.remoteDevice) await new Promise<void>(resolve => { w.__remoteSendRelease = () => { w.__remoteSendHold = false; resolve(); }; });
      let moodboardContext = '';
      for (const boardId of args.moodboardIds ?? []) {
        const board = await invoke<import('./moodboards').MoodboardDetail>('read_moodboard', { projectId: s.projectId, boardId });
        moodboardContext += `\n\nMoodboard: ${board.name} (ID: ${board.id}). Use pandacode_read_moodboard and pandacode_read_moodboard_image to see these visual references.`;
      }
      if (architect.get(s.id)) { architect.start(s.id, String(args.text) + moodboardContext, args.imageIds); break; }
      if (s.archived) throw new Error('Restore this task before starting it.');
      if (s.taskStage === 'completed') throw new Error('Reopen this task before starting it.');
      const text = typeof args.text === 'string' ? args.text.trim() + moodboardContext : '';
      if (!text) throw new Error('Write a message first.');
      if (new TextEncoder().encode(text).length > MESSAGE_LIMIT) throw new Error('Message and attached context must be under 16 MiB.');
      // As message_queue::send_origin, recorded at launch for this run's own follow-ups.
      previewRunOrigins.set(s.id, previewSendUnattended(s.id, args));
      s.status = 'running'; s.taskStage = 'in_progress'; s.completedAt = null; s.updatedAt = Date.now(); s.lastPromptAt = s.updatedAt; s.limitedAt = null; s.limitedUntil = null; s.resumeAtReset = false; if (s.title === 'New conversation') s.title = text.slice(0, 48); messages[s.id] ??= []; messages[s.id].push({ id: ++id, sessionId: s.id, role: 'user', content: text, createdAt: Date.now() });
      if (s.id === BRIEF_ID) { replayBrief(s); break; }
      agent({ sessionId: s.id, kind: 'status', text: 'Previewing response' });
      const tool: ToolActivity = { id: `preview-tool-${crypto.randomUUID()}`, name: 'Bash', status: 'running', input: 'npm test -- --runInBand', output: '' };
      const toolMessage: Message = { id: ++id, sessionId: s.id, role: 'tool', content: encodeTool(tool), createdAt: Date.now() };
      messages[s.id].push(toolMessage);
      activeTools.set(s.id, { activity: tool, message: toolMessage });
      agent({ sessionId: s.id, kind: 'tool', text: 'Bash', tool: { ...tool } });
      const output = shortReply ? 'All tests pass in the preview.' : 'This is the browser preview. Your task and conversation are saved in this preview session, but no agent or shell is running here.\n\nOpen the native PandaCode app to work with your files using Claude Code, Codex, or Kimi Code. The desktop app connects to the CLI tools installed on your machine.';
      let cursor = 0;
      const tick = () => {
        const next = output.slice(cursor, cursor + 13); cursor += 13;
        if (next.trim()) s.lastResponseAt = Date.now();
        agent({ sessionId: s.id, kind: 'text', text: next });
        if (tool.status === 'running' && cursor >= (shortReply ? 13 : slowTurn ? 26 : 130)) {
          tool.status = 'completed'; tool.output = sampleTestOutput;
          toolMessage.content = encodeTool(tool);
          agent({ sessionId: s.id, kind: 'tool', text: 'Bash completed', tool: { ...tool } });
          activeTools.delete(s.id);
        }
        // ?slowturn streams at a real agent's pace: the command runs ~2 s, then the reply arrives a few words at a time.
        if (cursor < output.length) timers.set(s.id, window.setTimeout(tick, shortReply ? 600 : slowTurn ? (cursor === 13 ? 2000 : 70) : 24)); else finish(s.id, output);
      };
      timers.set(s.id, window.setTimeout(tick, 200)); break;
    }
    case 'stop_session': {
      if (architect.isActive(args.sessionId)) { result = architect.control(args.sessionId, 'stop'); break; }
      const w = window as any;
      if (w.__stopHold) await new Promise<void>(resolve => { w.__stopRelease = () => { w.__stopHold = false; resolve(); }; });
      window.clearTimeout(timers.get(args.sessionId)); timers.delete(args.sessionId);
      finishTiming(args.sessionId);
      const pending = activeTools.get(args.sessionId);
      if (pending) {
        pending.activity.status = 'failed'; pending.activity.output = 'Canceled before completion (browser preview). No command was executed.';
        pending.message.content = encodeTool(pending.activity);
        agent({ sessionId: args.sessionId, kind: 'tool', text: 'Bash canceled', tool: { ...pending.activity } });
        activeTools.delete(args.sessionId);
      }
      const stopped = session(args.sessionId); stopped.status = 'idle'; if (stopped.goalState?.status === 'active') { stopped.goalState.status = 'paused'; emitGoal(stopped); } syncMirror(args.sessionId); agent({ sessionId: args.sessionId, kind: 'done', text: 'Stopped' }); break;
    }
    case 'retry_last_turn': {
      // lib.rs retry_last_turn: the failed last turn runs again on its saved prompt row (no new row is saved).
      const s = session(args.sessionId), w = window as any;
      ((w.__previewRetries ??= [])).push(args.sessionId);
      if (w.__previewRetryFails) throw new Error(w.__previewRetryFails);
      assertIdle(s);
      if (s.remoteDevice) throw new Error('Resume this task from the computer that runs it.');
      if (architect.get(s.id)) throw new Error('A team’s turns are retried by its architect. Use the team controls.');
      const list = messages[s.id] ?? [];
      const error = [...list].reverse().find(message => message.role === 'error');
      if (!error) throw new Error('Nothing to retry.');
      if (list.some(message => message.role === 'user' && message.id > error.id)) throw new Error('The last turn did not fail.');
      const prompt = [...list].reverse().find(message => message.role === 'user')?.content ?? '';
      s.status = 'running'; s.taskStage = 'in_progress'; s.updatedAt = Date.now(); s.lastPromptAt = s.updatedAt; s.limitedAt = null; s.limitedUntil = null; s.resumeAtReset = false;
      agent({ sessionId: s.id, kind: 'status', text: 'Retrying the failed turn' });
      timers.set(s.id, window.setTimeout(() => { if (timers.has(s.id)) { timers.delete(s.id); finish(s.id, `Retried “${String(prompt).slice(0, 80)}” — the preview run completed.`); } }, 500));
      break;
    }
    case 'respond_approval': case 'respond_user_input': break;
    case 'git_status': {
      const status = checkoutGit(args.sessionId), s = args.sessionId ? session(args.sessionId) : null;
      result = showFolders && s && s.projectId === 'project-1' ? { ...status, repos: folderRepos(s, status) } : status;
      break;
    }
    case 'git_diff': if (benchDiffs && BENCH_DIFFS[args.path]) { result = BENCH_DIFFS[args.path](); break; } result = `diff --git a/${args.path ?? 'src/components/search.ts'} b/${args.path ?? 'src/components/search.ts'}\nindex 64d221a..0e6c9ef 100644\n--- a/${args.path ?? 'src/components/search.ts'}\n+++ b/${args.path ?? 'src/components/search.ts'}\n@@ -12,5 +12,6 @@ export function mountSearch(items) {\n+  const index = createSearchIndex(items);\n+\n   input.addEventListener("input", () => {\n-    const index = createSearchIndex(items);\n-    renderAll(index.search(input.value));\n+    renderResults(index.search(input.value));\n   });\n }`; break;
    case 'git_stage': checkoutGit(args.sessionId).files.forEach(file => { if (args.paths.includes(file.path)) { file.index = args.staged ? 'M' : ' '; file.working = args.staged ? ' ' : 'M'; } }); break;
    case 'git_commit': {
      const checkout = checkoutGit(args.sessionId);
      if (!checkout.files.some(file => file.index !== ' ' && file.index !== '?')) throw new Error('Stage changes before committing.');
      checkout.files = checkout.files.filter(file => file.index === ' ' || file.index === '?'); result = 'Preview commit created'; break;
    }
    case 'commit_message_generate': result = 'feat: preview the commit message\n\nSample text the browser preview writes in place of an agent.'; break;
    case 'create_worktree': {
      const source = session(args.sessionId);
      const worktree = previewWorktree(source, args);
      const created: Session = { ...source, id: crypto.randomUUID(), pinned: false, sidebarOrder: null, worktreePath: worktree.path, worktreeBranch: worktree.branch, title: 'New conversation', mode: 'full', status: 'idle', createdAt: Date.now(), updatedAt: Date.now(), archived: false, resumeId: null, lastResponseAt: null, lastPromptAt: null, contextUsage: null, taskStage: 'pending', taskDescription: '', completedAt: null, issue: null, pullRequest: null };
      sessions.unshift(created); messages[created.id] = []; architect.inherit(created.id);
      // One outcome per additional repository checkout beside the new task, as the native reply carries.
      const web = showFolders && created.projectId === 'project-1' ? foldersOut(created.projectId).find(f => !f.isPrimary && f.path.endsWith('-web')) : undefined;
      result = { ...created, repos: web ? [{ label: folderLabel(web.path), result: { path: `${web.path}-worktrees/${worktree.branch.replaceAll('/', '-')}`, branch: worktree.branch } }] : [] };
      break;
    }
    case 'attach_worktree': {
      const s = session(args.sessionId);
      if (s.worktreePath || s.resumeId || (messages[s.id] ?? []).length || s.status === 'running' || s.status === 'waiting') throw new Error('This conversation already started. Create a new task in a worktree instead.');
      const worktree = previewWorktree(s, args);
      Object.assign(s, { worktreePath: worktree.path, worktreeBranch: worktree.branch, updatedAt: Date.now() }); result = s; break;
    }
    case 'git_compare': { const checkout = checkoutGit(args.sessionId); result = { base: args.base, files: [{ path: 'src/components/search.ts', index: 'M', working: ' ' }, { path: 'src/components/index.ts', index: 'A', working: ' ' }], commits: args.commit ? [{ hash: args.commit, short: String(args.commit).slice(0, 7), subject: 'Rebuild search index' }] : [{ hash: 'a'.repeat(40), short: 'aaaaaaa', subject: 'Rebuild search index' }, { hash: 'b'.repeat(40), short: 'bbbbbbb', subject: `Start ${checkout.branch}` }] }; break; }
    case 'git_compare_diff': result = `diff --git a/${args.path} b/${args.path}\nindex 64d221a..0e6c9ef 100644\n--- a/${args.path}\n+++ b/${args.path}\n@@ -1,2 +1,3 @@\n export const search = true;\n+export const indexed = true;\n`; break;
    case 'git_branches': { const checkout = checkoutGit(args.sessionId); result = { current: checkout.branch, defaultBranch: 'main', branches: [...new Set([checkout.branch, 'main', 'release/1.4', ...previewBranches])].filter(Boolean) }; break; }
    case 'git_switch_branch': {
      if (args.sessionId && session(args.sessionId).worktreePath) throw new Error('This task works in its own worktree; its branch stays as it is.');
      const checkout = checkoutGit(args.sessionId), branches = [...new Set([checkout.branch, 'main', 'release/1.4', ...previewBranches])].filter(Boolean);
      if (!branches.includes(String(args.branch))) throw new Error(`There is no local branch named ${args.branch}.`);
      checkout.branch = String(args.branch);
      const branchSnapshot = args.projectId ? previewBranchDesign.get(`${previewDesignRoute(args).key}\u0000${checkout.branch}`) : undefined;
      if (branchSnapshot) previewDesignFor(args).swapBranchState(branchSnapshot);
      result = { current: checkout.branch, defaultBranch: 'main', branches }; break;
    }
    case 'worktree_status': {
      const s = session(args.sessionId); if (!s.worktreePath) throw new Error('This task uses the main checkout.');
      const checkout = worktreeGit.get(s.worktreePath);
      const status = checkout ? { exists: true, branch: checkout.branch, changes: checkout.files.length, clean: !checkout.files.length, hasUpstream: pushedBranches.has(checkout.branch), ahead: pushedBranches.has(checkout.branch) ? 0 : 1, merged: mergedBranches.has(checkout.branch) } : { exists: false, branch: s.worktreeBranch ?? '', changes: 0, clean: true, hasUpstream: false, ahead: 0, merged: false };
      result = { ...status, repos: worktreeRepos(s, status) };
      break;
    }
    case 'worktree_paths': {
      const s = session(args.sessionId);
      if (!s.worktreePath) throw new Error('This task uses the main checkout.');
      const checkout = worktreeGit.get(s.worktreePath);
      const branch = checkout?.branch ?? s.worktreeBranch ?? '';
      const folders = foldersOut(s.projectId), primary = folders.find(f => f.isPrimary)!;
      const repos: { label: string; main: string; worktree: string | null; branch: string | null }[] = [{ label: folderLabel(primary.path), main: primary.path, worktree: s.worktreePath, branch: branch || null }];
      // The ?folders sample's web repository shares the task's branch beside its own folder.
      if (showFolders && s.projectId === 'project-1') {
        const web = folders.find(f => !f.isPrimary && f.path.endsWith('-web'));
        if (web && branch) repos.push({ label: folderLabel(web.path), main: web.path, worktree: `${web.path}-worktrees/${branch.replaceAll('/', '-')}`, branch });
      }
      result = { main: primary.path, path: s.worktreePath, branch: branch || null, repos };
      break;
    }
    case 'merge_worktree': {
      const s = session(args.sessionId); if (!s.worktreePath) throw new Error('This task uses the main checkout.');
      assertIdle(s);
      const checkout = worktreeGit.get(s.worktreePath); if (!checkout) throw new Error('The worktree folder is missing; recreate it first.');
      if (checkout.files.length) throw new Error('The worktree has uncommitted changes. Commit or discard them first; only committed work is merged.');
      const commits = mergedBranches.has(checkout.branch) ? 0 : 1;
      mergedBranches.add(checkout.branch);
      const merged = { branch: checkout.branch, target: 'main', commits, switchedFrom: null };
      result = { ...merged, repos: worktreeRepos(s, merged) }; break;
    }
    case 'remove_worktree': {
      const s = session(args.sessionId); if (!s.worktreePath) throw new Error('This task uses the main checkout.');
      assertIdle(s);
      const checkout = worktreeGit.get(s.worktreePath), branch = checkout?.branch ?? s.worktreeBranch ?? '';
      if (checkout?.files.length) throw new Error(`fatal: '${s.worktreePath}' contains modified or untracked files, use --force to delete it`);
      worktreeGit.delete(s.worktreePath);
      previewDesigns.delete(`worktree:${s.worktreePath}`);
      const deletable = args.deleteBranch && mergedBranches.has(branch);
      if (deletable) previewBranches.delete(branch);
      const removal = { removed: Boolean(checkout), branch, branchDeleted: Boolean(deletable), note: args.deleteBranch && !deletable && branch ? `Branch ${branch} was kept: error: the branch '${branch}' is not fully merged` : '' };
      result = { ...removal, repos: worktreeRepos(s, removal) }; break;
    }
    case 'recreate_worktree': {
      const s = session(args.sessionId); if (!s.worktreePath) throw new Error('This task uses the main checkout.');
      if (worktreeGit.has(s.worktreePath)) throw new Error('The worktree folder already exists.');
      if (!s.worktreeBranch || !previewBranches.has(s.worktreeBranch)) throw new Error('The worktree\u2019s branch is unknown; create a new worktree instead.');
      worktreeGit.set(s.worktreePath, { branch: s.worktreeBranch, isRepo: true, files: [] });
      const folders = foldersOut(s.projectId);
      const repos: { label: string; result?: unknown; error?: string }[] = [{ label: folderLabel(folders[0].path), result: s.worktreePath }];
      // Each repository recreates its own checkout, as the native reply lists.
      if (showFolders && s.projectId === 'project-1') {
        const web = folders.find(f => !f.isPrimary && f.path.endsWith('-web'));
        if (web) repos.push({ label: folderLabel(web.path), result: `${web.path}-worktrees/${s.worktreeBranch.replaceAll('/', '-')}` });
      }
      result = { ...s, repos }; break;
    }
    case 'git_push': { const checkout = checkoutGit(args.sessionId); pushedBranches.add(checkout.branch); result = `branch '${checkout.branch}' set up to track 'origin/${checkout.branch}'.`; break; }
    case 'github_status':
      if (ghScenario === 'status-failed') throw new Error('GitHub CLI status failed.');
      // The ?folders sample's web repository answers for itself, as the qualified command does.
      result = args.folder === 'orbit-web' && showFolders
        ? { installed: true, version: '2.62.0', authenticated: true, login: 'you', repo: { nameWithOwner: 'orbit-labs/orbit-web', defaultBranch: 'main', url: 'https://github.com/orbit-labs/orbit-web' }, error: null }
        : previewGhInstalled ? previewGithub.status(args.projectId) : { installed: false, version: null, authenticated: false, login: null, repo: null, error: null };
      break;
    case 'gh_status':
      if (ghScenario === 'status-failed') throw new Error('GitHub CLI status failed.');
      result = ghInstallInfo(); break;
    case 'gh_install':
      if (ghScenario === 'install-failed') throw new Error('Homebrew could not install GitHub CLI.');
      previewGhInstalled = true; result = ghInstallInfo(); break;
    case 'github_repos': result = structuredClone(previewRepos); break;
    // The sample orbit project has an app icon; others show the sidebar's default.
    case 'project_icon': result = args.projectId === 'project-1' ? 'data:image/svg+xml;base64,PHN2ZyB4bWxucz0naHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmcnIHZpZXdCb3g9JzAgMCAzMiAzMic+PGRlZnM+PGxpbmVhckdyYWRpZW50IGlkPSdnJyB4MT0nMCcgeTE9JzAnIHgyPScxJyB5Mj0nMSc+PHN0b3Agb2Zmc2V0PScwJyBzdG9wLWNvbG9yPScjN2M5Y2ZmJy8+PHN0b3Agb2Zmc2V0PScxJyBzdG9wLWNvbG9yPScjNWI1YmQ2Jy8+PC9saW5lYXJHcmFkaWVudD48L2RlZnM+PHJlY3Qgd2lkdGg9JzMyJyBoZWlnaHQ9JzMyJyByeD0nOCcgZmlsbD0ndXJsKCNnKScvPjxjaXJjbGUgY3g9JzE2JyBjeT0nMTYnIHI9JzcnIGZpbGw9J25vbmUnIHN0cm9rZT0nd2hpdGUnIHN0cm9rZS13aWR0aD0nMycvPjxjaXJjbGUgY3g9JzIzJyBjeT0nOScgcj0nMi41JyBmaWxsPSd3aGl0ZScvPjwvc3ZnPg==' : null; break;
    case 'github_repo_pulls': result = previewHub.pulls(String(args.repo)); break;
    case 'github_repo_issues': result = previewHub.issues(String(args.repo)); break;
    case 'github_repo_runs': result = previewHub.runs(String(args.repo)); break;
    case 'github_run_details': result = previewHub.runDetails(String(args.repo), Number(args.id)); break;
    case 'github_project_repos': result = projects.filter(p => p.id === 'project-1' || previewClones.has(p.id)).map(p => ({ projectId: p.id, repo: previewClones.get(p.id) ?? 'orbit-labs/orbit' })); break;
    case 'github_clone_repo': {
      const repo = String(args.repo), name = repo.split('/')[1] ?? repo, path = `${String(args.parent).replace(/\/$/, '')}/${name}`;
      if (projects.some(p => p.path === path)) throw new Error(`${path} already exists. Open it as a project instead, or choose another folder.`);
      const added: Project = { id: `project-${++id}`, name, path };
      projects = [...projects, added]; previewClones.set(added.id, repo); result = added; break;
    }
    case 'github_search': result = previewGithub.search(args.projectId, String(args.query ?? '')); break;
    case 'github_issues': result = previewGithub.issues(args.projectId, args.filter ?? {}); break;
    case 'github_resolve': result = previewGithub.resolve(args.projectId, (args.numbers ?? []) as number[]); break;
    case 'github_refresh_links': result = sessions.filter(s => s.projectId === args.projectId).flatMap(s => [s.issue, s.pullRequest].filter(Boolean).map(link => ({ sessionId: s.id, repo: '', link: previewGithub.refresh(s.projectId, link!) }))); break;
    case 'set_task_link': {
      const s = session(args.sessionId);
      if (!['issue', 'pull'].includes(args.kind)) throw new Error('Unknown link kind.');
      const link = args.link ? { ...args.link, checkedAt: Date.now() } : null;
      if (args.kind === 'pull') s.pullRequest = link; else s.issue = link;
      result = s; break;
    }
    case 'github_create_pull_request': {
      const s = session(args.sessionId), checkout = checkoutGit(s.id), repo = previewGithub.status(s.projectId).repo;
      if (!repo) throw new Error('This project has no GitHub remote.');
      if (checkout.files.length) throw new Error('Commit or stash your changes before opening a pull request. The Changes tab can commit them.');
      if (!checkout.branch || checkout.branch === args.base) throw new Error(`Create a branch other than ${args.base} before opening a pull request.`);
      if (!String(args.title ?? '').trim()) throw new Error('Give the pull request a title of up to 256 characters.');
      pushedBranches.add(checkout.branch);
      const number = previewGithub.nextNumber(s.projectId);
      s.pullRequest = { kind: 'pull', number, url: `${repo.url}/pull/${number}`, title: String(args.title).trim(), state: args.draft ? 'draft' : 'open', checkedAt: Date.now() };
      previewGithub.pulls.push({ projectId: s.projectId, number, title: s.pullRequest.title, body: String(args.body ?? ''), base: args.base, head: checkout.branch });
      result = s; break;
    }
    case 'github_pull_request': {
      // The ?folders sample's web repository serves its own linked pull request.
      if (args.folder === 'orbit-web' && showFolders) { result = previewGithub.detail('orbit-web', 57); break; }
      const s = session(args.sessionId); if (!s.pullRequest) throw new Error('This task has no linked pull request.');
      result = previewGithub.detail(s.projectId, s.pullRequest.number); break;
    }
    case 'github_merge_pull_request': {
      const s = session(args.sessionId); if (!s.pullRequest) throw new Error('This task has no linked pull request.');
      if (!['squash', 'merge', 'rebase'].includes(String(args.method))) throw new Error('Choose squash, merge or rebase.');
      previewGithub.merged.set(`${s.projectId}:${s.pullRequest.number}`, new Date().toISOString());
      s.pullRequest = { ...s.pullRequest, state: 'merged', checkedAt: Date.now() };
      result = s; break;
    }
    case 'github_pull_request_diff': {
      // The ?folders sample's web repository serves its own diff.
      if (args.folder === 'orbit-web' && showFolders) { result = { patch: 'diff --git a/src/refresh-button.tsx b/src/refresh-button.tsx\nindex 1111111..2222222 100644\n--- a/src/refresh-button.tsx\n+++ b/src/refresh-button.tsx\n@@ -1,3 +1,4 @@\n export function RefreshButton() {\n+  const [busy, setBusy] = useState(false);\n   return <button onClick={refresh}>Refresh</button>;\n }\n', truncated: false }; break; }
      const s = session(args.sessionId); if (!s.pullRequest) throw new Error('This task has no linked pull request.');
      result = { patch: previewGithub.diff, truncated: false }; break;
    }
    case 'github_detect_pull_request': {
      // The sample agent never mentions a PR; tests hook this command to simulate one.
      result = null; break;
    }
    case 'linked_pulls': {
      const s = session(args.sessionId);
      const pulls: LinkedPull[] = s.pullRequest ? [['', s.pullRequest]] : [];
      // The ?folders sample links one pull request per repository, the primary's legacy '' key first.
      if (showFolders && s.projectId === 'project-1') {
        if (!pulls.length) pulls.push(['', { kind: 'pull', number: 130, url: 'https://github.com/orbit-labs/orbit/pull/130', title: 'Debounce library search', state: 'open', checkedAt: now }]);
        pulls.push(['orbit-labs/orbit-web', { kind: 'pull', number: 57, url: 'https://github.com/orbit-labs/orbit-web/pull/57', title: 'Refresh button polish', state: 'open', checkedAt: now }]);
      }
      result = pulls; break;
    }
    case 'github_link_pull_request': {
      const s = session(args.sessionId), repo = previewGithub.status(s.projectId).repo;
      if (!repo) throw new Error('This project has no GitHub remote.');
      const reference = String(args.reference ?? '').trim();
      const number = /^#?\d+$/.test(reference) ? Number(reference.replace('#', '')) : Number(reference.match(new RegExp(`github\\.com/${repo.nameWithOwner}/pull/(\\d+)`, 'i'))?.[1] ?? NaN);
      if (!(number > 0)) throw new Error(reference.includes('/pull/') ? `That pull request is not in ${repo.nameWithOwner}.` : 'Enter a pull request number or its GitHub URL.');
      const pull = previewGithub.pulls.find(p => p.projectId === s.projectId && p.number === number);
      if (!pull) throw new Error(`Pull request #${number} was not found.`);
      s.pullRequest = { kind: 'pull', number, url: `${repo.url}/pull/${number}`, title: pull.title, state: 'open', checkedAt: Date.now() };
      result = s; break;
    }
    case 'task_token_usage': result = { input: 91234, cacheRead: 1000000, cacheWrite: 45000, output: 152340, firstUsed: Date.now() - 86400000, lastUsed: Date.now() - 300000 }; break;
    case 'token_saver_tools': result = previewToolsReply(); break;
    case 'token_saver_install': {
      if (!previewTools[String(args.tool)]) throw new Error('Unknown tool.');
      await new Promise(resolve => setTimeout(resolve, 500));
      previewTools[String(args.tool)].installed = true;
      result = previewToolsReply(); break;
    }
    case 'themes_list': result = previewThemes.list(); break;
    case 'theme_import': result = previewThemes.import(String(args.path ?? '')); break;
    case 'theme_install': result = previewThemes.install(String(args.extensionId ?? '')); break;
    case 'theme_remove': previewThemes.remove(String(args.id ?? '')); result = null; break;
    case 'android_setup': {
      for (const [step, label] of ['Installing Java (openjdk@21)…', 'Installing Android command-line tools…', 'Accepting the Android SDK licenses…', 'Downloading the emulator and Android 15 (about 2 GB)…', 'Creating a Pixel 9 emulator…'].entries()) {
        emit('android-setup', { step: step + 1, total: 5, label, done: false, error: null });
        await new Promise(resolve => setTimeout(resolve, 120));
      }
      emit('android-setup', { step: 5, total: 5, label: 'Android emulator ready', done: true, error: null });
      result = 'Pixel_9_API_35'; break;
    }
    case 'cloud_connections': result = previewCloud.connections(); break;
    case 'cloud_connect': ((window as any).__cloudConnects ??= []).push({ provider: args.provider, options: args.options ?? {} }); result = previewCloud.connect(args.provider, args.key, args.options ?? {}); emit('vm-changed', {}); break;
    case 'cloud_disconnect': result = previewCloud.disconnect(args.provider); emit('vm-changed', {}); break;
    case 'cloud_set_inherit_environment': result = previewCloud.setInheritEnvironment(args.provider, args.inherit); break;
    case 'cloud_setup_sandboxes': result = previewCloud.setupSandboxes(); emit('vm-changed', {}); break;
    case 'cloud_colab_sign_in_start': result = previewCloud.colabSignInStart(args.authMode, args.oauthConfigPath); break;
    case 'cloud_colab_sign_in_status': result = previewCloud.colabSignInStatus(); break;
    case 'cloud_colab_usage': result = previewCloud.colabUsage(); break;
    case 'cloud_colab_sign_in_cancel': result = previewCloud.colabSignInCancel(); break;
    case 'cloud_colab_config': {
      const config = previewCloud.colabConfig();
      result = { ...config, uvxInstalled: previewUvxInstalled, colabCliInstalled: previewColabCliInstalled || config.colabCliInstalled }; break;
    }
    case 'cloud_colab_uv_install': previewUvxInstalled = true; result = { installed: true, version: '0.10.0', install: 'brew install uv', path: '/opt/homebrew/bin/uvx' }; break;
    case 'cloud_colab_set_config': {
      const config = await previewCloud.colabSetConfig(args);
      result = { ...config, uvxInstalled: previewUvxInstalled, colabCliInstalled: previewColabCliInstalled || config.colabCliInstalled }; break;
    }
    case 'cloud_colab_install_cli': {
      if (!previewUvxInstalled) throw new Error('Install uv first.');
      const config = previewCloud.colabConfig();
      if (config.connected) result = previewCloud.colabInstallCli();
      else { previewColabCliInstalled = true; result = { ...config, colabCliInstalled: true }; }
      break;
    }
    case 'cloud_colab_thread_runtimes': result = previewCloud.colabThreadRuntimes(args.sessionId, args.refresh); break;
    case 'cloud_colab_runtime_action': result = await previewCloud.colabRuntimeAction(args.sessionId, args.endpoint, args.action); break;
    case 'cloud_instabox_images': result = previewCloud.instaboxImages(); break;
    case 'cloud_instabox_set_image': result = previewCloud.setInstaboxImage(args.image); break;
    case 'cloud_digitalocean_catalog': result = previewCloud.digitalOceanCatalog(); break;
    case 'cloud_digitalocean_set_options': result = previewCloud.setDigitalOceanOptions(args.region, args.size); break;
    case 'cloud_machines': result = previewCloud.list(); break;
    case 'cloud_create': result = previewCloud.create(args.provider, args.name); break;
    case 'cloud_power': result = previewCloud.power(args.id, args.action); break;
    case 'cloud_frame': result = await previewCloud.frame(args.id); break;
    case 'cloud_input': result = previewCloud.input(args.id, args.input); break;
    case 'vm_status': result = previewVm.status(); break;
    case 'vm_setup': result = previewVm.setup(); break;
    case 'vm_show': result = previewVm.show(args.name); break;
    case 'vm_create': result = previewVm.create(args.image, args.name); break;
    case 'vm_power': result = previewVm.power(args.name, args.action, args.share); break;
    case 'vm_frame': result = await previewVm.frame(args.name); break;
    case 'vm_input': result = previewVm.input(args.name, args.input); break;
    case 'vm_desktop': result = previewVm.desktop(args.name); break;
    case 'progress_list': result = previewProgress.list(args.sessionId); break;
    case 'progress_media': result = previewProgress.media(args.sessionId, args.id); break;
    case 'progress_thumb': result = previewProgress.thumb(args.sessionId, args.id); break;
    case 'progress_clear': result = previewProgress.clear(args.sessionId); break;
    case 'design_list': result = previewDesignFor(args).list(); break;
    case 'design_read': result = previewDesignFor(args).read(args.name, args.exact); break;
    case 'design_comments': result = previewDesignFor(args).comments(); break;
    case 'design_save_comments': result = previewDesignFor(args, true).saveComments(args.comments, args.mutation, args.expectedModified); studioDesignChanged(args, 'comments'); break;
    case 'design_write': result = previewDesignFor(args, true).write(args.name, args.html, args.expectedModified, args.createOnly, args.place, args.placeNear, args.sessionId, args.restoreToken); studioDesignChanged(args, 'board', (result as { name: string }).name); break;
    // As native `ipc.rs`: the event names the board by its stored spelling, never the requested case variant.
    case 'design_delete': {
      const board = previewDesignFor(args, true).deleteBoard(args.name, args.expectedModified);
      result = board;
      studioDesignChanged(args, 'board', board.name);
      break;
    }
    case 'design_rename': {
      result = previewDesignFor(args, true).rename(args.name, args.newName, args.expectedModified, names => {
        emit('design-changed', { projectId: args.projectId, sessionId: args.sessionId ?? null, origin: 'studio', kind: 'board', ...names });
      });
      break;
    }
    case 'design_system_read': result = previewDesignFor(args).systemRead(); break;
    case 'design_doc_read': result = previewDesignFor(args).designDocRead(); break;
    case 'design_doc_save':
      result = previewDesignFor(args, true).designDocSave(args.designDoc, args.expectedDesignDocModified, args.repairDesignDocUnverified);
      studioDesignChanged(args, 'system'); break;
    case 'design_system_save': result = previewDesignFor(args, true).systemSave(args.tokens, args.rules, args.expectedModified, args.repairUnverified, args.designDoc, args.expectedDesignDocModified, args.repairDesignDocUnverified); studioDesignChanged(args, 'system'); break;
    case 'design_system_extract': {
      const extracted = previewDesignFor(args, true).systemExtract(args.overwrite, args.expectedModified, args.repairUnverified);
      result = extracted;
      if (extracted.saved !== false) studioDesignChanged(args, 'system');
      break;
    }
    case 'design_canvas_read': result = previewDesignFor(args).canvasRead(); break;
    case 'design_canvas_save': result = previewDesignFor(args, true).canvasSave(args.canvas, args.updates, args.expectedModified); studioDesignChanged(args, 'canvas'); break;
    case 'design_canvas_repack': {
      const repacked = previewDesignFor(args, true).canvasRepack(args.measuredHeights, args.expectedModified);
      result = repacked;
      // As native: a repack that moved nothing wrote nothing.
      if (repacked.moved.length) studioDesignChanged(args, 'canvas');
      break;
    }
    case 'design_audit': result = previewDesignFor(args).audit(args.name, args.exact); break;
    case 'skills_list': case 'skills_import_folder': case 'skills_import_github': case 'skills_activate':
    case 'skills_deactivate': case 'skills_deactivate_all': case 'skills_matrix': case 'skills_scan': case 'skills_remove':
    case 'skills_found':
      result = previewSkills.call(command, args); break;
    case 'skill_manager_list': result = previewSkillManager.list(args); break;
    case 'skill_manager_set': result = previewSkillManager.set(args as { name: string; enabled: boolean; projectId?: string }); break;
    case 'skill_manager_preview': result = await previewSkillManager.preview(args as { source: string }); break;
    case 'skill_manager_add': result = await previewSkillManager.add(args as { source: string; skills: string[]; harnesses: string[]; projectId?: string }); break;
    case 'skill_manager_add_library': result = await previewSkillManager.addLibrary(args as { source: string; skills: string[] }); break;
    case 'skill_manager_reset': result = previewSkillManager.reset(args as { projectId?: string }); break;
    case 'skill_manager_restore': result = previewSkillManager.restore(args as { name: string; projectId?: string }); break;
    case 'skill_manager_uninstall': result = previewSkillManager.uninstall(args as { name: string; projectId?: string }); break;
    case 'skill_manager_undo_uninstall': result = previewSkillManager.undoUninstall(args as { id: string; projectId?: string }); break;
    case 'simulator_axe_install': result = previewSimulator.installAxe(); break;
    case 'simulator_status': result = previewSimulator.status(); break;
    case 'simulator_pose': result = await previewSimulator.pose(args.udid, args.pose); break;
    case 'simulator_create_duo': result = previewSimulator.createDuo(); break;
    case 'simulator_select': result = previewSimulator.select(args.udid); break;
    case 'simulator_power': result = previewSimulator.power(args.udid, Boolean(args.on)); break;
    case 'simulator_frame': result = await previewSimulator.frame(args.udid, Number(args.after ?? 0)); break;
    case 'simulator_input': result = previewSimulator.input(args.udid, args.input); break;
    case 'simulator_appearance': result = previewSimulator.appearance(args.mode); break;
    case 'simulator_capture': result = await previewSimulator.capture(args.udid); break;
    case 'list_files': {
      if (args.sessionId && !sessions.some(s => s.id === args.sessionId)) throw new Error('Task not found.');
      // The ?folders sample's web repository and plain docs folder list their own trees.
      const folderFiles = args.folder === 'orbit-web'
        ? (String(args.path) === 'src' ? [{ name: 'app.tsx', isDir: false }, { name: 'theme.css', isDir: false }] : String(args.path) ? [] : [{ name: 'src', isDir: true }, { name: 'package.json', isDir: false }, { name: 'index.html', isDir: false }])
        : args.folder === 'orbit-docs'
          ? (String(args.path) ? [] : [{ name: 'setup.md', isDir: false }, { name: 'guide.md', isDir: false }])
          : null;
      if (folderFiles) { result = folderFiles.map(f => ({ ...f, path: [args.path, f.name].filter(Boolean).join('/') })) satisfies FileEntry[]; break; }
      result = previewExplorer.list(args); break;
    }
    case 'search_files': {
      if (args.sessionId && !sessions.some(s => s.id === args.sessionId)) throw new Error('Task not found.');
      const query = String(args.query ?? '').trim().toLocaleLowerCase().replace(/\/$/, '');
      // Each folder searches its own files; the primary keeps the sample checkout.
      const pool = args.folder === 'orbit-web' ? ['src/app.tsx', 'src/theme.css', 'package.json']
        : args.folder === 'orbit-docs' ? ['setup.md', 'guide.md']
        : previewWorkspaceFiles;
      const files = pool.map(path => ({ path, isDir: false }));
      // Folders join typed queries only, like the native index.
      const folders = query && !args.folder ? ['src', 'src/components', 'src/lib', 'public', 'docs'].map(path => ({ path, isDir: true })) : [];
      result = [...files, ...folders]
        .filter(entry => entry.path.toLocaleLowerCase().includes(query))
        .map(entry => ({ name: entry.path.split('/').pop()!, ...entry }))
        .sort((a, b) => Number(b.name.toLocaleLowerCase().startsWith(query)) - Number(a.name.toLocaleLowerCase().startsWith(query)) || Number(a.isDir) - Number(b.isDir) || a.path.localeCompare(b.path))
        .slice(0, Math.min(100, Math.max(1, Number(args.limit) || 40))) satisfies FileEntry[];
      break;
    }
    case 'search_text': {
      // Sample source stands in for every script; Markdown files read as the sample README.
      const query = String(args.query ?? '');
      let pattern: RegExp;
      try {
        const source = args.regex ? query : query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
        pattern = new RegExp(args.wholeWord ? `\\b(?:${source})\\b` : source, args.matchCase ? 'g' : 'gi');
      } catch (error) { throw new Error(`Invalid regular expression: ${(error as Error).message}`); }
      const pool = args.folder === 'orbit-web' ? ['src/app.tsx', 'src/theme.css']
        : args.folder === 'orbit-docs' ? ['setup.md', 'guide.md']
        : previewWorkspaceFiles.filter(path => /\.(ts|md)$/.test(path));
      const files = pool.map(path => {
        const lines = (path.endsWith('.md') ? sampleReadme : sampleSource).split('\n');
        const matches = lines.flatMap((line, index) => {
          const text = line.trimStart(), ranges = [...text.matchAll(pattern)].filter(m => m[0]).map(m => [m.index!, m.index! + m[0].length]);
          return ranges.length ? [{ line: index + 1, text, ranges }] : [];
        });
        return { path, matches };
      }).filter(file => file.matches.length);
      result = { files, truncated: false };
      break;
    }
    case 'import_prompt_image': {
      // Any picked or pasted image becomes a small PNG id; the thumbnail is a yellow swatch.
      if (!args.path && !args.dataUrl) throw new Error('Choose an image to attach.');
      const name = String(args.name || String(args.path ?? '').split('/').pop() || 'Image.png');
      if (/\.(svg|gif|heic)$/i.test(name)) throw new Error('Choose a PNG, JPEG or WebP image. HEIC, GIF and SVG are not supported yet.');
      result = { id: crypto.randomUUID(), name, width: 1280, height: 800, thumbnail: String(args.dataUrl ?? '').startsWith('data:image/png') ? args.dataUrl : 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==' };
      break;
    }
    // Any registry ID shows the yellow swatch; native reads browser-captures/<id>.png.
    case 'prompt_image': result = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(String(args.id)) ? 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==' : null; break;
    // The preview browser exposes pasted images as files, so the native fallback only
    // matters to tests, which provide the base64 through the invoke hook.
    case 'read_clipboard_image': result = null; break;
    // Desktop-only text fallback for Linux webviews that refuse navigator.clipboard (#713).
    case 'read_clipboard_text': result = null; break;
    case 'reveal_path': {
      // Tests read `__revealCalls` and set `__revealFail = 'message'` to make the next reveal throw it.
      const w = window as any;
      (w.__revealCalls ??= []).push(String(args.path ?? ''));
      const fail = w.__revealFail;
      if (fail) { w.__revealFail = undefined; throw new Error(String(fail)); }
      if (!String(args.path ?? '').startsWith('/')) throw new Error('This attachment is no longer on this computer.');
      break;
    }
    case 'dragged_file_paths': result = []; break;
    case 'read_document': {
      const path = String(args.path ?? ''), name = path.split('/').pop() || 'Document';
      if (!path.startsWith('/')) throw new Error('Choose the document with the picker or drop it onto the message.');
      if (/\.(zip|dmg|bin)$/i.test(name)) throw new Error('No readable text was found in this document. It may be scanned images only.');
      const pdf = /\.pdf$/i.test(name);
      result = { name, path, size: pdf ? 48210 : 1830, method: pdf ? 'spotlight' : /\.(docx?|rtf|odt)$/i.test(name) ? 'textutil' : 'text', truncated: /large/i.test(name), text: pdf ? 'Product brief\n\nGoal: make search feel instant.\nSuccess: results appear while typing, under 100 ms.' : '# Notes\n\nKeyboard shortcuts should mirror the menu bar.' };
      break;
    }
    case 'describe_folder': {
      const path = String(args.path ?? '');
      if (!path.startsWith('/')) throw new Error('Choose the folder with the picker or drop it onto the message.');
      if (/\.[a-z0-9]{1,5}$/i.test(path)) throw new Error('This is not a folder.');
      result = { name: path.split('/').pop() || path, path, files: 14, folders: 4, truncated: false, listing: 'src/\n  components/\n    Button.tsx\n    Card.tsx\n  main.ts\npublic/\n  favicon.svg\nREADME.md\npackage.json' };
      break;
    }
    case 'resolve_workspace_files': {
      const root = (args.sessionId ? session(args.sessionId).worktreePath : undefined) || projects.find(project => project.id === args.projectId)?.path;
      result = (args.paths as string[]).slice(0, 32).flatMap(input => {
        let path = input.replace(/(?::\d+(?::\d+)?|#L\d+(?:-L?\d+)?)$/, '').replace(/^\.\//, '');
        if (path.startsWith('file://')) { try { path = decodeURIComponent(new URL(path).pathname); } catch { return []; } }
        if (root && path.startsWith(root + '/')) path = path.slice(root.length + 1);
        const matches = previewWorkspaceFiles.filter(file => file === path || (!path.includes('/') && file.endsWith('/' + path)));
        return matches.length === 1 ? [{ input, path: matches[0], previewable: isPreviewableFile(matches[0]) }] : [];
      }); break;
    }
    case 'prepare_file_preview': {
      const path = String(args.path);
      if (!previewWorkspaceFiles.includes(path) || !isPreviewableFile(path)) throw new Error('This file cannot be previewed in the browser.');
      result = { path, name: path.split('/').pop(), url: 'http://127.0.0.1:4179/preview/' + encodeURIComponent(args.sessionId ?? args.projectId) + '/' + path.split('/').map(encodeURIComponent).join('/') }; break;
    }
    case 'tool_image': {
      // A drawn stand-in for an image an agent viewed (tool-row thumbnails).
      // Absolute or checkout-relative, like the real command; never `..` or network paths.
      if (!/^(file:\/\/)?[^\\]*\.(png|jpe?g|gif|webp)$/i.test(String(args.path)) || /(^|\/)\.\.(\/|$)|^(file:)?\/\//.test(String(args.path).replace(/^file:\/\/(?=\/[^/])/, ''))) throw new Error('Only PNG, JPEG, GIF and WebP images can be shown');
      const name = String(args.path).split('/').pop()?.replace(/[<>&"']/g, '') ?? '';
      const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="320" height="200"><rect width="320" height="200" rx="10" fill="#1f3a5f"/><rect x="16" y="16" width="288" height="24" rx="6" fill="#3d6aa8"/><rect x="16" y="52" width="180" height="132" rx="8" fill="#e8eef7"/><text x="250" y="124" fill="#fffcef" font-family="sans-serif" font-size="14" text-anchor="middle">${name}</text></svg>`;
      result = `data:image/svg+xml;base64,${btoa(svg)}`; break;
    }
    case 'workspace_checkout_id': result = previewDesignFor(args).checkoutId; break;
    case 'workspace_image': {
      if (args.sessionId != null || args.expectedCheckout !== undefined) {
        const projectId = args.projectId ?? sessions.find(session => session.id === args.sessionId)?.projectId;
        const { checkoutId } = previewDesignFor({ projectId, sessionId: args.sessionId });
        if (args.expectedCheckout !== checkoutId) throw new Error('The workspace checkout token is missing or changed.');
      }
      result = previewWorkspaceImage(args.path); break;
    }
    // Sample documents are the test fixtures, served by the dev server.
    case 'read_document_file': {
      const sample = ({ pdf: 'sample.pdf', docx: 'sample.docx', xlsx: 'sample.xlsx', png: 'sample.png', svg: 'sample.svg' } as Record<string, string>)[String(args.path).split('.').pop()!.toLowerCase()];
      const response = sample && await fetch(`/tests/fixtures/${sample}`);
      if (!response || !response.ok) throw new Error('Only PDF, Word (.docx) and spreadsheet files can be shown');
      result = await response.arrayBuffer();
      break;
    }
    // Like `Store::workspace_root`: a task on another computer has no checkout here.
    case 'read_file': {
      const mirror = args.sessionId ? sessions.find(s => s.id === args.sessionId)?.remoteDevice : null;
      if (mirror) throw new Error(`This task runs on ${mirror.name}.`);
      // Folder-qualified reads come from the ?folders sample's extra folders.
      if (args.folder) { result = String(args.path).endsWith('.md') ? sampleReadme : sampleSource; break; }
      const isDesignDoc = typeof args.path === 'string'
        && args.path.replace(/\\/g, '/').replace(/^(?:\.\/+)+/, '').replace(/\/+$/, '').toLowerCase() === 'design.md';
      if (isDesignDoc && args.projectId) {
        const doc = previewDesignFor(args).designDocRead();
        if (doc.designDocUnverified) throw new Error(doc.designDocWarning ?? 'DESIGN.md could not be verified.');
        if (!doc.hasDesignDoc) throw new Error('DESIGN.md does not exist.');
        if (args.stamp !== undefined && args.stamp !== null) {
          let matches = false;
          if (typeof args.stamp === 'string') {
            try {
              const parsed = parseDesignDocStamp(args.stamp);
              matches = parsed.checkoutId === (doc.checkoutId ?? '') && parsed.modified === (doc.designDocModified ?? 0);
            } catch {
              matches = false;
            }
          }
          if (!matches) {
            throw new Error('DESIGN.md changed while opening it. Reopen the file to load its latest version.');
          }
        }
        result = doc.designDoc ?? '';
        break;
      }
      result = previewExplorer.read(args, /\.(md|markdown)$/i.test(args.path) ? sampleReadme : args.path.endsWith('.json') ? '{\n  "name": "orbit",\n  "private": true,\n  "type": "module"\n}' : args.path.endsWith('.html') ? '<!doctype html>\n<html><head><title>Orbit</title></head><body><h1>Orbit</h1></body></html>' : args.path.endsWith('.svg') ? '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><circle cx="8" cy="8" r="6"/></svg>' : sampleSource);
      break;
    }
    case 'workspace_file_stamp': {
      const isDesignDoc = typeof args.path === 'string'
        && args.path.replace(/\\/g, '/').replace(/^(?:\.\/+)+/, '').replace(/\/+$/, '').toLowerCase() === 'design.md';
      if (isDesignDoc && args.projectId) {
        const doc = previewDesignFor(args).designDocRead();
        if (doc.designDocUnverified) throw new Error(doc.designDocWarning ?? 'DESIGN.md could not be verified.');
        if (!doc.hasDesignDoc) throw new Error('DESIGN.md does not exist.');
        result = `${doc.checkoutId ?? ''}\n${doc.designDocModified ?? 0}`;
        break;
      }
      result = previewExplorer.stamp(args); break;
    }
    case 'manage_workspace_entry': result = previewExplorer.manage(args, projects.find(project => project.id === args.projectId)?.path ?? ''); break;
    case 'write_workspace_file': {
      const isDesignDoc = typeof args.path === 'string'
        && args.path.replace(/\\/g, '/').replace(/^(?:\.\/+)+/, '').replace(/\/+$/, '').toLowerCase() === 'design.md';
      if (isDesignDoc && args.projectId) {
        const hasStamp = args.stamp !== undefined && args.stamp !== null;
        if (hasStamp) {
          if (typeof args.stamp !== 'string') throw new Error(DESIGN_DOC_CONFLICT);
          const parsed = parseDesignDocStamp(args.stamp);
          const design = previewDesignFor({ ...args, expectedCheckout: parsed.checkoutId }, true);
          const current = design.designDocRead();
          if (current.designDocUnverified) {
            throw new Error('DESIGN.md conflict: existing DESIGN.md could not be verified because it is unreadable or oversized. Inspect and repair it before saving.');
          }
          const saved = design.designDocSave(String(args.content ?? ''), parsed.modified);
          studioDesignChanged(args, 'system');
          result = formatDesignDocStamp(saved.checkoutId ?? '', saved.designDocModified ?? 0, parsed.format);
          break;
        }
        const design = previewDesignFor(args, true);
        const current = design.designDocRead();
        if (current.designDocUnverified) {
          throw new Error('DESIGN.md conflict: existing DESIGN.md could not be verified because it is unreadable or oversized. Inspect and repair it before saving.');
        }
        if (!current.hasDesignDoc) {
          throw new Error('DESIGN.md does not exist.');
        }
        if ((args.expected ?? '') !== (current.designDoc ?? '')) {
          throw new Error(DESIGN_DOC_CONFLICT);
        }
        const saved = design.designDocSave(String(args.content ?? ''), current.designDocModified);
        studioDesignChanged(args, 'system');
        result = formatDesignDocStamp(saved.checkoutId ?? '', saved.designDocModified ?? 0, 'newline');
        break;
      }
      const original = await invoke<string>('read_file', args);
      previewExplorer.save(args, original); result = null; break;
    }
    case 'open_workspace_file': result = null; break;
    case 'get_metrics': result = { coreRssBytes: 0, activeAgents: timers.size, activeTerminals: 0, databaseBytes: 0 }; break;
    case 'get_terminal_activity': result = { running: false, processNames: [], uncertain: false }; break;
    case 'get_run_script': result = null; break;
    case 'get_run_script_preview': result = null; break;
    case 'get_terminal_preferences': result = {}; break;
    case 'start_run_script_terminal':
    case 'start_harness_terminal': case 'start_terminal': {
      const terminalId = 'preview-terminal-' + crypto.randomUUID(); result = terminalId;
      // A Muse login runs `muse login` directly in the PTY, not typed into a shell after it opens.
      if (args.loginProvider) ((window as any).__terminalWrites ??= []).push('muse login\r');
      window.setTimeout(() => emit('terminal-event', { terminalId, data: args.loginProvider ? '\x1b[38;5;108mPandaCode browser preview\x1b[0m\r\n$ muse login\r\n' : '\x1b[38;5;108mPandaCode browser preview\x1b[0m\r\nA real PTY is available in the desktop app.\r\n\r\n$ ' }), 100); break;
    }
    // Tests: `window.__terminalWrites` records what went into a terminal (a Sign in command, say).
    case 'write_terminal': { ((window as any).__terminalWrites ??= []).push(String(args.data)); emit('terminal-event', { terminalId: args.terminalId, data: args.data === '\r' ? '\r\nPreview mode — no commands executed.\r\n$ ' : args.data }); break; }
    case 'resize_terminal': case 'close_terminal': break;
    default: throw new Error(`Unknown preview command: ${command}`);
  }
  return structuredClone(result) as T;
}
