import { t } from './i18n.ts';
import './motion.css';
import './tray-popover.css';
import { accentTokens } from './palette-core';
import { CLASSIC } from './palette';
import { parseHex } from './color';
import { call, preview } from './bridge';
import { escape, icon } from './dom';
import { providerLogo } from './provider-logos';
import type { AgentUsage } from './agent-usage';
import { clockLabel, printedReset, statusLabel } from './usage-labels';
import type { ProviderId } from './types';
import { errorText } from './error-text';

/* The menu bar popover: a slim list of running, waiting and finished tasks plus plan usage. */
interface TrayTask { id: string; title: string; project: string; provider: ProviderId; at: number; failed?: boolean }
interface TraySnapshot { running: TrayTask[]; waiting: TrayTask[]; finished: TrayTask[]; usage: AgentUsage[]; checking: boolean; askingClaude?: boolean }

const NAMES: Partial<Record<ProviderId, string>> = { claude: 'Claude', codex: 'Codex', kimi: 'Kimi', glm: 'GLM', opencode: 'OpenCode', kilo: 'Kilo', goose: 'Goose', qwen: 'Qwen', letta: 'Letta', fx: 'fx', antigravity: 'Antigravity', grok: 'Grok', mimo: 'MiMo', alibaba: 'Alibaba', deepseek: 'DeepSeek', pi: 'Pi', cline: 'Cline', muse: 'Muse', commandcode: 'Command Code', omp: 'Oh My Pi', 'github-copilot': 'Copilot', devin: 'Devin', zcode: 'ZCode', hermes: 'Hermes', cursor: 'Cursor', vibe: 'Vibe', local: 'Local Models' };
const root = document.documentElement;

function refreshTheme(): void {
  try { root.dataset.theme = localStorage.getItem('pandacode.theme') === 'light' ? 'light' : 'dark'; } catch { /* Default to dark. */ }
  // The classic accent lives in the workspace stylesheet; derive it here instead.
  if (!root.style.getPropertyValue('--accent')) {
    for (const [name, value] of Object.entries(accentTokens(parseHex(CLASSIC)!.rgb, root.dataset.theme as 'light' | 'dark'))) root.style.setProperty(name, value);
  }
}
refreshTheme();
// The workspace changed light/dark or its palette: start over with the new colors.
window.addEventListener('storage', event => { if (event.key === 'pandacode.theme' || event.key === 'pandacode.palette') location.reload(); });

const host = document.querySelector<HTMLDivElement>('#app')!;
host.innerHTML = `<main class="tray" aria-label="PandaCode"><header class="tray-header"><img class="tray-mark" src="/icon.svg" alt=""><strong>PandaCode</strong><span class="tray-summary"></span><button type="button" class="tray-icon-button tray-open-app" aria-label="Open PandaCode" title="Open PandaCode">${icon('external')}</button></header><div class="tray-alert"><span class="tray-alert-icon" data-state-tone="danger" aria-hidden="true" hidden>${icon('alert')}</span><span class="tray-alert-text" role="alert"></span><button type="button" class="tray-icon-button tray-alert-dismiss" aria-label="Dismiss error" hidden>${icon('close')}</button></div><div class="tray-body"></div><footer class="tray-footer"><button type="button" class="tray-open-app">Open PandaCode</button><button type="button" class="tray-quit">Quit</button></footer></main>`;
const body = host.querySelector<HTMLDivElement>('.tray-body')!;
const alertBox = host.querySelector<HTMLDivElement>('.tray-alert')!;
const alertText = alertBox.querySelector<HTMLElement>('.tray-alert-text')!;
const summary = host.querySelector<HTMLSpanElement>('.tray-summary')!;
let snapshot: TraySnapshot | null = null;

function duration(ms: number): string {
  const minutes = Math.max(0, Math.floor(ms / 60000));
  if (minutes < 1) return 'now';
  if (minutes < 60) return `${minutes}m`;
  if (minutes < 1440) return `${Math.floor(minutes / 60)}h${minutes % 60 ? ` ${minutes % 60}m` : ''}`;
  return `${Math.floor(minutes / 1440)}d`;
}
function resetLabel(value?: string | null): string {
  const reset = value ? new Date(value).getTime() : NaN;
  if (!Number.isFinite(reset)) return '';
  const left = reset - Date.now();
  return left <= 0 ? t('reset due') : left < 86_400_000 ? t`resets in ${duration(left)}` : t`resets ${new Date(reset).toLocaleDateString([], { weekday: 'short', month: 'short', day: 'numeric' })}`;
}
const tone = (value: number) => value >= 95 ? 'exhausted' : value >= 80 ? 'high' : 'normal';
const name = (id: string) => NAMES[id as ProviderId] ?? id;

function row(task: TrayTask, kind: 'running' | 'waiting' | 'finished'): string {
  const elapsed = duration(Date.now() - task.at);
  const sub = [task.project, kind === 'finished' ? (elapsed === 'now' ? t('just now') : t`${elapsed} ago`) : elapsed].filter(Boolean).join(' · ');
  const status = kind === 'running' ? `<span class="tray-spinner" aria-label="${t('Running')}"></span>`
    : kind === 'waiting' ? `<span class="tray-pill">${t('Respond')}</span>`
    : task.failed ? `<span class="tray-result failed" aria-label="${t('Failed')}">${icon('close')}</span>` : `<span class="tray-result" aria-label="${t('Done')}">${icon('check')}</span>`;
  return `<button type="button" class="tray-row" data-id="${escape(task.id)}"><span class="tray-logo">${providerLogo(task.provider)}</span><span class="tray-text"><span class="tray-title">${escape(task.title || t('Untitled task'))}</span><span class="tray-sub">${escape(sub)}</span></span>${status}</button>`;
}

/** While PandaCode runs Claude Code for the Claude check, its row says so (and appears for it if it had none). */
function withAsking(usage: AgentUsage[], asking: boolean): AgentUsage[] {
  if (!asking || usage.some(item => item.provider === 'claude')) return usage;
  return [{ provider: 'claude', status: 'ready', windows: [], checkedAt: 0, stale: false } as unknown as AgentUsage, ...usage];
}

function usageBlock(usage: AgentUsage, asking = false): string {
  const windows = usage.windows.map(window => {
    const value = Math.min(100, Math.max(0, window.usedPercent));
    // Without a timestamp, the reset as Claude Code printed it, without its time zone and in this menu's case ("resets Nov 15 at 8pm").
    const reset = resetLabel(window.resetsAt) || printedReset(window).replace(/\s*\([^)]*\)\s*$/, '').replace(/^R/, 'r');
    return `<div class="tray-window" data-tone="${tone(value)}"><span class="tray-window-label">${escape(window.label)}</span><span class="tray-bar" role="progressbar" aria-label="${escape(`${name(usage.provider)} ${window.label}`)}" aria-valuemin="0" aria-valuemax="100" aria-valuenow="${Math.round(value)}"><span style="width:${value}%"></span></span><span class="tray-percent">${Math.round(value)}%</span>${reset ? `<span class="tray-reset">${escape(reset)}</span>` : ''}</div>`;
  }).join('');
  const plan = usage.plan ? `<span class="tray-chip">${escape(usage.plan)}</span>` : '';
  // A saved snapshot keeps its windows and says when it was taken; a result
  // with nothing to show keeps its row with the panel's short state label.
  const saved = usage.stale && usage.checkedAt > 0 ? `saved ${clockLabel(usage.checkedAt)}` : '';
  const stale = usage.stale ? `<span class="tray-stale" title="${escape(statusLabel(usage))}">${escape(saved || 'stale')}</span>` : '';
  const state = asking && usage.provider === 'claude' ? '<p class="tray-state tray-asking">Asking Claude Code…</p>'
    : !usage.windows.length ? `<p class="tray-state">${escape(statusLabel(usage) || 'No limits reported')}</p>` : '';
  return `<div class="tray-usage"><div class="tray-usage-head"><span class="tray-logo">${providerLogo(usage.provider)}</span><span>${escape(name(usage.provider))}</span>${plan}${stale}</div>${windows}${state}</div>`;
}

/** Why the last click or load failed (open, refresh, show, quit); shown above the list until dismissed or the next action. */
let failure = '';
let loadFailed = false;
/** The live region (text only, never the Dismiss button) stays put and is rewritten only when the text changes, so a screen reader announces it once. */
function setFailure(text: string): void {
  if (text === failure) return;
  failure = text;
  alertText.textContent = text;
  alertBox.classList.toggle('is-open', text !== '');
  for (const node of alertBox.querySelectorAll<HTMLElement>('.tray-alert-icon, .tray-alert-dismiss')) node.hidden = text === '';
  resize();
}
function fail(error: unknown): void {
  loadFailed = false;
  setFailure(errorText(error));
  if (snapshot) { snapshot = { ...snapshot, checking: false }; render(); }
}
function resize(): void {
  void call('tray_resize', { height: Math.ceil(host.querySelector('.tray')!.getBoundingClientRect().height) }).catch(() => undefined);
}

function render(): void {
  if (!snapshot) return;
  const { running, waiting, finished, checking } = snapshot;
  const usage = withAsking(snapshot.usage, Boolean(snapshot.askingClaude));
  const parts = [running.length && `${running.length} running`, (waiting.length + finished.length) && `${waiting.length + finished.length} to review`].filter(Boolean);
  summary.textContent = parts.length ? parts.join(' · ') : 'All quiet';
  const sections = ([[t('Running'), running, 'running'], ['Needs you', waiting, 'waiting'], ['Finished', finished, 'finished']] as const)
    .filter(([t, tasks]) => tasks.length)
    .map(([label, tasks, kind]) => `<section class="tray-section"><h2>${label}</h2>${tasks.map(task => row(task, kind)).join('')}</section>`).join('');
  const usageBody = usage.length ? usage.map(item => usageBlock(item, Boolean(snapshot!.askingClaude))).join('') : `<p class="tray-quiet">${checking ? 'Checking plan limits…' : 'No plan limits reported.'}</p>`;
  const focused = (document.activeElement as HTMLElement | null)?.dataset.id;
  body.innerHTML = `${sections || `<p class="tray-quiet tray-empty">${t('No agents running.')}</p>`}<section class="tray-section tray-plan"><h2>${t('Plan usage')}<button type="button" class="tray-icon-button tray-refresh${checking ? ' checking' : ''}" aria-label="${t('Refresh usage')}" title="${t('Refresh usage')}"${checking ? ' aria-busy="true"' : ''}>${icon('refresh')}</button></h2>${usageBody}</section>`;
  if (focused) body.querySelector<HTMLElement>(`.tray-row[data-id="${CSS.escape(focused)}"]`)?.focus();
  resize();
}

/** `tray_snapshot` lists every task under the agents and store locks, and a usage check sends one `tray-changed` per
 * provider, so loads are single flight: one request at a time, and a change that lands meanwhile only marks the list
 * stale (`again`) for one more request once it answers — a burst of any size costs at most two. The latest request's
 * ticket still guards the reply, so nothing older can put back a stale state (such as a finished check's spinner). */
let loadTicket = 0, loading = false, again = false;
/** The popover hides on blur (tray.rs), and shows focused: a hidden popover loads nothing until it is shown again. */
const hidden = (): boolean => document.hidden || !document.hasFocus();
function load(): void {
  if (hidden() && snapshot) return;
  if (loading) { again = true; return; }
  loading = true; again = false;
  void request(++loadTicket).finally(() => {
    loading = false;
    if (again) load();
  });
}
async function request(ticket: number): Promise<void> {
  try {
    const next = await call<TraySnapshot>('tray_snapshot');
    if (ticket !== loadTicket) return;
    snapshot = next;
    if (loadFailed) { loadFailed = false; setFailure(''); }
    render();
  } catch (error) {
    if (ticket !== loadTicket) return;
    setFailure(errorText(error)); loadFailed = true;
  }
}
/** Shown again: always one fresh snapshot (coalesced with the `tray-changed` the show sends), so nothing that changed
 * while hidden, and no elapsed time, is left over from the last look. */
function shownAgain(): void {
  if (!hidden()) load();
}
window.addEventListener('focus', shownAgain);
document.addEventListener('visibilitychange', shownAgain);

host.addEventListener('click', event => {
  const target = (event.target as HTMLElement).closest<HTMLElement>('button');
  if (!target) return;
  if (target.classList.contains('tray-alert-dismiss')) { loadFailed = false; setFailure(''); host.querySelector<HTMLElement>('.tray-open-app')?.focus(); return; }
  // A failure stays up (and is announced once) until an action succeeds or it is dismissed.
  const act = (done: Promise<unknown>) => void done.then(() => { loadFailed = false; setFailure(''); }, fail);
  if (target.classList.contains('tray-row')) act(call('tray_open', { sessionId: target.dataset.id }));
  else if (target.classList.contains('tray-refresh')) { if (snapshot) { snapshot = { ...snapshot, checking: true }; render(); } act(call('tray_refresh_usage')); }
  else if (target.classList.contains('tray-open-app')) act(call('tray_show_app'));
  else if (target.classList.contains('tray-quit')) act(call('tray_quit'));
});
document.addEventListener('keydown', event => {
  // Best-effort: the popover closing is the only feedback and a failed hide has nothing to tell the user.
  if (event.key === 'Escape') { void call('tray_hide').catch(() => undefined); return; }
  if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
  const rows = [...body.querySelectorAll<HTMLElement>('.tray-row')];
  if (!rows.length) return;
  event.preventDefault();
  const at = rows.indexOf(document.activeElement as HTMLElement);
  const next = at < 0 ? (event.key === 'ArrowDown' ? 0 : rows.length - 1) : Math.min(rows.length - 1, Math.max(0, at + (event.key === 'ArrowDown' ? 1 : -1)));
  rows[next].focus();
});

if (preview) void import('./preview').then(({ listen }) => listen('tray-changed', load));
else void import('@tauri-apps/api/event').then(({ listen }) => listen('tray-changed', load));
load();
