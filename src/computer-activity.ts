import { call, preview, subscribe } from './bridge';
import { escape, icon } from './dom';
import { errorText } from './error-text';

/** One `computer_activity` entry: an act batch, app action, handoff or denial (docs/computer-use.md). */
export type ComputerOutcome = 'ok' | 'failed' | 'denied' | 'not_done';
export type ComputerActivity = { at: number; sessionId: string; taskTitle?: string; agent: string; app: string; summary: string; ok: boolean; outcome?: ComputerOutcome };
/** Label and icon tone per outcome: only a failure is red; a denial or an unfinished handoff is the user's choice. */
const OUTCOMES: Record<ComputerOutcome, { label: string; tone: string; icon: string; text: string }> = {
  ok: { label: '', tone: 'ready', icon: 'check', text: '' },
  failed: { label: 'Failed', tone: 'danger', icon: 'alert', text: 'ds-danger' },
  denied: { label: 'Denied', tone: 'worker-idle', icon: 'close', text: 'computer-activity-neutral' },
  not_done: { label: 'Not done', tone: 'worker-idle', icon: 'close', text: 'computer-activity-neutral' },
};
/** Older native builds send only `ok`. */
export const activityOutcome = (entry: ComputerActivity): ComputerOutcome =>
  entry.outcome && entry.outcome in OUTCOMES ? entry.outcome : entry.ok ? 'ok' : 'failed';

/** Native keeps 200; the card shows the newest 50. */
const SHOWN = 50;
/** The audit log native appends to in the app data folder (activity.rs `LOG_FILE`). */
export const ACTIVITY_LOG = 'computer-activity.jsonl';
const listen = subscribe as (name: string, callback: (event: unknown) => void) => Promise<() => void>;

export function validActivity(value: unknown): value is ComputerActivity {
  const entry = value as Partial<ComputerActivity> | null;
  return Boolean(entry) && typeof entry!.at === 'number' && typeof entry!.summary === 'string' && typeof entry!.ok === 'boolean';
}

/** `3:04 PM` today, `Tue 3:04 PM` within the last week, `Dec 2, 3:04 PM` before that. */
export function activityTime(date: Date, now = new Date()): string {
  const time: Intl.DateTimeFormatOptions = { hour: 'numeric', minute: '2-digit' };
  if (date.toDateString() === now.toDateString()) return date.toLocaleTimeString([], time);
  const recent = now.getTime() - date.getTime() < 6 * 24 * 60 * 60 * 1000;
  return date.toLocaleString([], recent ? { weekday: 'short', ...time } : { month: 'short', day: 'numeric', ...time });
}

function rowHtml(entry: ComputerActivity): string {
  const date = new Date(entry.at);
  const who = [entry.agent || 'Agent', entry.app, entry.taskTitle].filter(Boolean).map(text => escape(String(text))).join(' · ');
  const outcome = activityOutcome(entry), look = OUTCOMES[outcome];
  return `<div class="setting-row computer-activity-row" data-ok="${entry.ok}" data-outcome="${outcome}"><div><span class="computer-permission-icon" data-state-tone="${look.tone}" aria-hidden="true">${icon(look.icon)}</span><span class="computer-activity-text"><strong>${escape(entry.summary)}</strong><small>${look.label ? `<span class="${look.text}">${look.label}</span> · ` : ''}${who}</small></span></div><time datetime="${date.toISOString()}">${escape(activityTime(date))}</time></div>`;
}

const listHtml = (entries: ComputerActivity[]) => entries.length
  ? entries.slice(0, SHOWN).map(rowHtml).join('')
  : '<p class="computer-apps-empty">No activity yet. What agents do in apps shows here.</p>';

/** Shows the log in the file manager (selected, never opened) through `reveal_path`. */
/** `reveal_path`'s refusal of a missing file (lib.rs), and the OS's own not-found wording. */
const NOT_FOUND = /no longer on this computer|not found|no such file/i;
async function revealLog(): Promise<void> {
  const dir = preview ? '/preview/app-data' : await (await import('@tauri-apps/api/path')).appDataDir();
  await call('reveal_path', { path: `${dir.replace(/[\\/]+$/, '')}/${ACTIVITY_LOG}` });
}

/** Settings → Computer use → Recent activity: `computer_activity()` (newest first), then each `computer-activity` event prepended. */
export function mountComputerActivity(host: HTMLElement): () => void {
  host.innerHTML = '<div class="settings-heading"><h3 id="computer-activity-title">Recent activity</h3><button type="button" class="ds-btn computer-activity-log" data-tip="Show the activity log file">Open log</button></div><p class="computer-activity-log-error settings-embed-error" role="alert" hidden></p><div class="settings-group computer-activity-list"><p class="dialog-loading">Loading…</p></div>';
  const list = host.querySelector<HTMLElement>('.computer-activity-list')!;
  const logError = host.querySelector<HTMLElement>('.computer-activity-log-error')!;
  host.querySelector('.computer-activity-log')!.addEventListener('click', () => {
    logError.hidden = true;
    revealLog().catch(err => {
      logError.textContent = NOT_FOUND.test(errorText(err)) ? 'There is no activity log yet: it starts with the first action an agent takes.' : `Couldn’t open the activity log: ${errorText(err)}`;
      logError.hidden = false;
    });
  });
  let entries: ComputerActivity[] = [], disposed = false, loaded = false;
  /** Live entries held (newest last) until a load succeeds; a failed load keeps its error and Retry up. */
  let pending: ComputerActivity[] = [];
  const render = () => { if (!disposed) list.innerHTML = listHtml(entries); };
  const append = (event: unknown) => {
    if (!validActivity(event)) return;
    if (!loaded) { pending = [...pending, event].slice(-SHOWN); return; }
    entries = [event, ...entries].slice(0, SHOWN); render();
  };
  let unlisten: (() => void) | undefined;
  void listen('computer-activity', append).then(stop => { if (disposed) stop(); else unlisten = stop; }).catch(err => console.warn('Computer use activity unavailable.', err));
  const load = () => call<unknown[]>('computer_activity').then(result => {
    // Entries that arrived while loading and aren't in the result yet go on top.
    const fetched = (Array.isArray(result) ? result : []).filter(validActivity);
    const fresh = pending.filter(entry => !fetched.some(old => old.at === entry.at && old.summary === entry.summary)).reverse();
    entries = [...fresh, ...fetched].slice(0, SHOWN); pending = []; loaded = true; render();
  }).catch(err => {
    if (!disposed) list.innerHTML = `<p class="settings-embed-error" role="alert">${escape(errorText(err, 'Recent activity couldn’t be loaded.'))}</p><button type="button" class="ds-btn computer-activity-retry">Retry</button>`;
  });
  list.addEventListener('click', event => {
    if (!(event.target as Element).closest('.computer-activity-retry')) return;
    list.innerHTML = '<p class="dialog-loading">Loading…</p>';
    void load();
  });
  void load();
  return () => { disposed = true; unlisten?.(); };
}
