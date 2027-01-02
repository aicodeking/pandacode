import { subscribe } from './bridge';
import { escape, icon } from './dom';
import { NEW_TASK_DRAFT, type PersistedDrafts } from './launch-restore';
import type { PromptAttachment } from './attachments';

/* PandaCode Connect start progress (docs/remote-access.md): while `remote_start_task`
 * waits for another computer to find or clone the project, the host reports its stages
 * (`task.progress`, re-emitted here as `remote://start-progress`) and the New task shows
 * them in a strip above the composer, like a cloud task's (src/cloud-agents.ts). A
 * failure stays there with Retry until the next send or Dismiss. */

export type RemoteStartStage = 'connecting' | 'finding' | 'downloading' | 'preparing' | 'starting' | 'error';
/** `remote://start-progress`, validated natively (`remote/start.rs` `progress_payload`). */
export interface RemoteStartProgress { deviceId: string; startId?: string | null; repo?: string | null; stage: Exclude<RemoteStartStage, 'connecting'>; percent?: number | null; detail?: string | null;
  /** Why it failed, when native code knows: `gh_signed_out`, `gh_host_outdated` (that computer is also too old to be
   * signed in from here), `gh_git_unset` (gh is signed in there, but git there doesn't use it), `not_saved` (it ran there, could not be saved here and was stopped), `may_have_run` (nobody can say how it ended), or `stop_confirmed` (after that: its computer stopped it before it made a task); `detail` is then this
   * app's own text, never the host's. This window's own `gh_signed_in`: signed in since (`githubSignedIn`). */
  reason?: string | null;
  /** Made from a reply's bare text: a host's own frame that gave a reason wins (it can name the user to sign in as). */
  fromReply?: boolean;
  /** This computer linked a start whose reply was lost to its host task (`resume_start`). */
  attached?: boolean }
export interface RemoteStart {
  sessionId: string; deviceId: string; device: string; repo: string | null; stage: RemoteStartStage; percent: number | null; detail: string | null; reason?: string | null; retry?: () => void; onStage?: (start: RemoteStart) => void; cancelling?: boolean; startId?: string;
  /** Stop reached no confirmation yet (`remote_cancel_start` answered `pending`); `offline`: that computer can't be told now. `giveUp` ends the start here. `cancelError`: latest refusal reason from a background cancel retry. */
  unconfirmed?: boolean; offline?: boolean; giveUp?: () => void; cancelError?: string | null;
  /** The start's reply was lost (`pending`): the mirror row exists, its host task may not yet. `attached`: it does now. */
  waiting?: boolean; attached?: boolean; mirrorId?: string; settle?: (error?: Error) => void;
}

type Drafts = Pick<PersistedDrafts, 'get' | 'set' | 'delete' | 'keys' | 'attachments' | 'setAttachments' | 'setNote' | 'flush'>;
/** Drafts key of a prompt whose start has not linked yet: `start:<project id>:<start id>`. */
const START_DRAFT = 'start:';
const isStartDraft = (key: string): boolean => key.startsWith(START_DRAFT);
/** A new id per deliberate attempt: the host remembers a failed or cancelled one. */
export const newStartId = (sessionId: string): string => `${sessionId}.${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;
/** Stores a prompt being sent to another computer, apart from what is typed meanwhile, until its start ends. */
export function keepStartDraft(drafts: Drafts, startId: string, projectId: string, text: string, attachments: readonly PromptAttachment[]): void {
  const key = `${START_DRAFT}${projectId}:${startId}`;
  drafts.set(key, text); drafts.setAttachments(key, attachments); drafts.flush();
}
/** The start linked (the prompt was sent), or failed and the caller put the prompt back first. */
export function dropStartDraft(drafts: Drafts, startId: string): void {
  for (const key of [...drafts.keys()]) if (isStartDraft(key) && key.endsWith(`:${startId}`)) drafts.delete(key);
}
/** `remote_starts`: this run's starts by id. One in no list is from before PandaCode was quit. */
export interface StartsReply { pending: string[]; linked: string[]; failed: string[] }
/** A stored prompt whose start did not link. `unsure`: nobody here knows how it ended, so the task may run there. `why`:
 * how it failed, when this page heard it. */
export interface UnsentStart { sessionId: string; projectId: string; text: string; attachments: PromptAttachment[]; unsure: boolean; why?: string }
/** The line shown above a prompt given back this way. */
export const unsentNote = (start: Pick<UnsentStart, 'unsure' | 'why'>): string | undefined => start.unsure ? 'This was being sent to another computer, which may already be working on it. Check there before you send it again.' : start.why;
/** Why a start failed. One whose task ran and was stopped there (`not_saved`) says so itself. */
const failure = ({ stage, reason, detail }: RemoteStartProgress): string | undefined => stage !== 'error' || !detail ? undefined : reason === 'not_saved' ? detail : `This was not started on the other computer: ${detail}`;
/** Stored prompts this page found at load, by start id, until their start is known to have ended. */
const found = new Map<string, (linked: boolean, unsure?: boolean, why?: string) => void>();
/** At load: gives back (`restore`) only the stored prompts whose start is over and did not link. One still pending (the
 * page was reloaded, or this is a second one) waits for that start's last frame: a prompt that was sent is never offered again. */
export async function settleStartDrafts(drafts: Drafts, starts: () => Promise<StartsReply>, restore: (start: UnsentStart) => void): Promise<void> {
  for (const key of [...drafts.keys()].filter(isStartDraft)) {
    const at = key.lastIndexOf(':'), startId = key.slice(at + 1);
    found.set(startId, (linked, unsure = false, why) => {
      found.delete(startId);
      const text = drafts.get(key), attachments = drafts.attachments(key);
      if (!linked && text !== undefined) restore({ sessionId: startId.slice(0, startId.lastIndexOf('.')), projectId: key.slice(START_DRAFT.length, at), text, attachments, unsure, why });
      drafts.delete(key);
    });
  }
  if (!found.size) return;
  await listen();
  // Unanswered: the prompt comes back rather than being lost, with the note that it may have been sent.
  const known = await starts().catch((error: unknown) => { console.warn('Could not ask which starts are pending.', error); return { pending: [], linked: [], failed: [] } as StartsReply; });
  for (const [startId, settle] of [...found]) if (!known.pending.includes(startId)) settle(known.linked.includes(startId), !known.failed.includes(startId));
}
/** Puts such a prompt before its project's New task text; one already there (another page put it back) is not doubled. */
export function restoreStartDraft(drafts: Drafts, start: UnsentStart): void {
  const key = NEW_TASK_DRAFT + start.projectId, typed = drafts.get(key), again = typed === start.text || typed?.startsWith(`${start.text}\n`);
  const kept = drafts.attachments(key), items = [...start.attachments.filter(item => !kept.some(other => other.id === item.id)), ...kept];
  drafts.set(key, again ? typed! : [start.text, typed].filter(Boolean).join('\n')); drafts.setAttachments(key, items); drafts.flush();
  const note = unsentNote(start);
  if (note) drafts.setNote(key, note);
}
/** The drafts without those prompts, for boot's check of deleted threads (a start's key names no thread). */
export const threadDrafts = (drafts: Drafts): Pick<Map<string, string>, 'keys' | 'delete'> => ({
  keys: () => new Map([...drafts.keys()].filter(key => !isStartDraft(key)).map(key => [key, ''])).keys(), delete: id => drafts.delete(id),
});

const EVENT = 'remote://start-progress';
const STAGES: readonly RemoteStartStage[] = ['connecting', 'finding', 'downloading', 'preparing', 'starting', 'error'];
const starts = new Map<string, RemoteStart>();
let listening: Promise<unknown> | undefined;
let observer: MutationObserver | undefined;

export function startStageText(start: Pick<RemoteStart, 'stage' | 'repo' | 'percent' | 'detail'>): string {
  const repo = start.repo ?? 'the repository';
  switch (start.stage) {
    case 'connecting': return 'Connecting to computer';
    case 'finding': return start.repo ? `Finding ${repo}` : 'Finding the project';
    case 'downloading': return `Downloading ${repo}${start.percent == null ? '' : ` · ${Math.round(start.percent)}%`}`;
    case 'preparing': return 'Preparing checkout';
    case 'starting': return start.detail || 'Starting agent';
    case 'error': return `Could not start: ${start.detail || 'the other computer did not answer'}`;
  }
}

/** Reasons whose text is a whole sentence that names the computer: shown without "Could not start:". */
const OWN_TEXT = ['gh_signed_out', 'gh_host_outdated', 'gh_git_unset', 'gh_signed_in', 'not_saved', 'may_have_run', 'stop_confirmed'];

/** GitHub is signed in on `deviceId` (any status Settings → Agent sign-in reads says so, however it was signed in): its starts that failed on that only need Retry now. */
export function githubSignedIn(deviceId: string): void {
  for (const [id, start] of starts) {
    if (start.deviceId !== deviceId || start.stage !== 'error' || !['gh_signed_out', 'gh_host_outdated'].includes(start.reason ?? '')) continue;
    starts.set(id, { ...start, reason: 'gh_signed_in', detail: `GitHub is now signed in on ${start.device}. Press Retry to start the task.` });
  }
  syncRemoteStartStrip();
}

export const remoteStart = (sessionId: string): RemoteStart | undefined => starts.get(sessionId);

/** Which computers are reachable changed: a stop one of them has not confirmed says which it waits for. */
export function syncStartPresence(online: (deviceId: string) => boolean): void {
  for (const start of starts.values()) if (start.unconfirmed) start.offline = !online(start.deviceId);
  syncRemoteStartStrip();
}

/** A stop nobody confirmed yet, with a way to have the prompt back meanwhile. */
function stoppingStrip(start: RemoteStart): string {
  const text = start.offline ? `Stopping… ${start.device} is offline. It will be told to stop when it is back.`
    : start.cancelError ? `Stopping… ${start.device} refused to stop (${start.cancelError}). Trying again…`
    : `Stopping… ${start.device} has not confirmed yet.`;
  return `<div class="remote-start-strip ds-status-row" data-stage="stopping" data-wrap><span class="remote-start-status ds-status-row-main" role="status"><span class="support-spinner" data-state-tone="remote" aria-hidden="true"></span><span class="remote-start-text ds-status-row-text">${escape(text)}</span></span><button type="button" class="ds-btn" data-remote-start="give-up"><span>Get my prompt back</span></button></div>`;
}

/** The strip above a New task's composer while it starts on another computer, or ''.
 * A start whose stages show in the transcript's turn (`onStage`) shows here only its failure and an unconfirmed Stop. */
export function remoteStartStrip(sessionId: string): string {
  const start = starts.get(sessionId);
  if (start?.cancelling && start.unconfirmed && start.stage !== 'error') return stoppingStrip(start);
  if (!start || (start.onStage && start.stage !== 'error')) return '';
  const failed = start.stage === 'error', determinate = start.stage === 'downloading' && start.percent != null;
  const lead = failed && ['gh_signed_in', 'stop_confirmed'].includes(start.reason ?? '') ? icon('check').replace('<svg ', '<svg data-state-tone="success" ') : failed ? icon('alert').replace('<svg ', '<svg data-state-tone="danger" ') : '<span class="support-spinner" data-state-tone="remote" aria-hidden="true"></span>';
  const step = failed ? '' : ` aria-description="Step ${STAGES.indexOf(start.stage) + 1} of ${STAGES.length - 1}"`;
  const bar = determinate ? `<progress class="remote-start-bar" max="100" value="${Math.round(start.percent!)}" aria-label="Download progress"></progress>` : '';
  // gh isn't signed in there: sign it in from Settings → Connections → Remote access → Agent sign-in (the message
  // keeps the command). Its text names the computer, so the device label isn't repeated before it.
  // An older host can't be signed in from here: its text says what to do instead, with no button.
  const gh = failed && OWN_TEXT.includes(start.reason ?? '') && Boolean(start.detail);
  const github = gh && start.reason === 'gh_signed_out' ? `<button type="button" class="remote-start-retry ds-btn" data-action="remote-github-sign-in" data-device="${escape(start.deviceId)}">${icon('github')}<span>Sign in to GitHub on ${escape(start.device)}</span></button>` : '';
  const text = gh ? start.detail! : startStageText(start);
  const actions = failed ? `${github}<button type="button" class="remote-start-retry ds-btn" data-remote-start="retry">${icon('refresh')}<span>${start.reason === 'may_have_run' ? 'Send again anyway' : 'Retry'}</span></button><button type="button" class="remote-start-dismiss ds-status-row-icon" data-remote-start="dismiss" aria-label="Dismiss" title="Dismiss">${icon('close')}</button>` : '';
  return `<div class="remote-start-strip ds-status-row" data-stage="${start.stage}"${gh ? ' data-gh' : ''}><span class="remote-start-status ds-status-row-main" role="${failed ? 'alert' : 'status'}"${step}>${lead}<span class="remote-start-text ds-status-row-text"${failed ? ` title="${escape(gh ? text : `${start.device} · ${text}`)}"` : ''}>${gh ? '' : `<span class="remote-start-device">${escape(start.device)}</span> · `}${escape(text)}</span></span>${bar}${actions}</div>`;
}

/** Redraws the strip in place (never the composer), for the task whose prompt is shown. */
export function syncRemoteStartStrip(): void {
  const composer = document.querySelector('#composer-area #composer'), old = document.querySelector<HTMLElement>('#composer-area .remote-start-strip');
  const id = document.querySelector<HTMLTextAreaElement>('#prompt')?.dataset.sessionId;
  const markup = id ? remoteStartStrip(id) : '';
  if (old) {
    const template = document.createElement('template'); template.innerHTML = markup;
    const next = template.content.firstElementChild;
    // Unchanged: left alone, so nothing is read out twice. Changed: the same button keeps focus.
    if (!next) old.remove();
    else if (!old.isEqualNode(next)) {
      const focused = old.contains(document.activeElement) ? (document.activeElement as HTMLElement).dataset.remoteStart : undefined;
      old.replaceWith(next);
      if (focused) next.querySelector<HTMLElement>(`[data-remote-start="${focused}"]`)?.focus({ preventScroll: true });
    }
  }
  else if (markup && composer) composer.insertAdjacentHTML('beforebegin', markup);
  watch();
}

/** Keeps the strip when the composer area re-renders, only while there is one to show. */
function watch(): void {
  const area = document.querySelector('#composer-area');
  if (!starts.size || !area) { observer?.disconnect(); observer = undefined; return; }
  if (observer) return;
  observer = new MutationObserver(() => {
    const id = document.querySelector<HTMLTextAreaElement>('#prompt')?.dataset.sessionId;
    if (id && starts.has(id) !== Boolean(document.querySelector('#composer-area .remote-start-strip'))) syncRemoteStartStrip();
  });
  observer.observe(area, { childList: true });
}

/** A host's stage: matched by start id, or by computer when the frame has none (an older host). A frame with an
 * unknown start id is another start's (a machine thread's, say) and changes nothing here. */
export function onRemoteStartProgress(event: RemoteStartProgress): void {
  if (!event || !STAGES.includes(event.stage)) return;
  if (event.startId && (event.attached || event.stage === 'error')) found.get(event.startId)?.(Boolean(event.attached), event.reason === 'may_have_run', failure(event));
  const start = [...starts.values()].find(item => event.startId ? item.startId === event.startId : item.deviceId === event.deviceId && item.stage !== 'error');
  if (!start || start.deviceId !== event.deviceId) return;
  // A confirmed stop only ends the doubt about a start that may have run.
  if (event.reason === 'stop_confirmed' ? start.reason !== 'may_have_run' : event.fromReply && start.stage === 'error' && start.reason) return;
  // A frame that arrives late never moves a start backwards, except into an error.
  if (event.stage !== 'error' && STAGES.indexOf(event.stage) < STAGES.indexOf(start.stage)) return;
  Object.assign(start, { stage: event.stage, repo: event.repo ?? start.repo, percent: event.stage === 'downloading' ? event.percent ?? null : null, detail: event.stage === 'error' || event.stage === 'starting' ? event.detail ?? null : null, reason: event.stage === 'error' ? event.reason ?? null : null, cancelError: event.stage === 'starting' && event.reason === 'cancel_refused' ? event.detail ?? null : event.stage === 'error' || event.attached ? null : start.cancelError });
  start.onStage?.(start);
  if (event.attached) { start.attached = true; if (start.waiting) start.settle?.(); }
  // A start being cancelled, or one whose reply was lost, ends with this frame.
  if (event.stage === 'error' && (start.cancelling || start.waiting)) start.settle?.(new Error(start.detail || 'the other computer did not answer'));
  syncRemoteStartStrip();
}

function listen(): Promise<unknown> {
  // bridge.ts has no typed overload for this event.
  return listening ??= (subscribe as unknown as (name: string, callback: typeof onRemoteStartProgress) => Promise<() => void>)(EVENT, onRemoteStartProgress).catch(() => { listening = undefined; });
}

const message = (error: unknown): string => error instanceof Error ? error.message : typeof error === 'string' ? error : 'the other computer did not answer';

/** Runs `start` (the `remote_start_task` call, given the start id to pass as `startId`)
 * with progress shown for `sessionId`. Resolves or rejects like `start`; a failure stays
 * as the strip's error, whose Retry calls `retry` (default: send the composer again).
 * With `onStage`, each stage goes to it instead of the strip, which then shows only a failure. */
export async function trackRemoteStart<T>(sessionId: string, target: { deviceId: string; name: string }, start: (startId: string) => Promise<T>, retry?: () => void, onStage?: (start: RemoteStart) => void, attempt = newStartId(sessionId)): Promise<T> {
  await listen();
  const entry: RemoteStart = { sessionId, deviceId: target.deviceId, device: target.name, repo: null, stage: 'connecting', percent: null, detail: null, retry, onStage, startId: attempt };
  starts.set(sessionId, entry);
  syncRemoteStartStrip();
  // Settled early by a cancellation, by the error frame of a start being cancelled, and,
  // once the reply was lost, by the task attaching or failing.
  let ended: Promise<void> = new Promise((resolve, reject) => { entry.settle = error => error ? reject(error) : resolve(); });
  ended.catch(() => undefined);
  try {
    const call = start(attempt);
    call.catch(() => undefined);
    const result = await Promise.race([call, ended.then(() => call)]);
    const reply = result as { sessionId?: unknown; pending?: unknown } | null;
    if (reply?.pending === true && !entry.attached && starts.get(sessionId) === entry) {
      // The failure's frame overtook this reply.
      if (entry.stage === 'error') throw new Error(entry.detail || 'the other computer did not answer');
      // The start is still open there: Stop cancels it until the task attaches or fails.
      entry.waiting = true;
      if (typeof reply?.sessionId === 'string') entry.mirrorId = reply.sessionId;
      ended = new Promise((resolve, reject) => { entry.settle = error => error ? reject(error) : resolve(); });
      await ended;
    }
    starts.delete(sessionId);
    return result;
  } catch (error) {
    if (starts.get(sessionId) === entry) {
      // A stopped start says nothing more, unless its task may still run there.
      if (entry.cancelling && entry.reason !== 'may_have_run') starts.delete(sessionId);
      else Object.assign(entry, { stage: 'error', cancelling: false, percent: null, waiting: false, detail: entry.stage === 'error' && entry.detail ? entry.detail : message(error) });
    }
    throw error;
  } finally { entry.settle = undefined; syncRemoteStartStrip(); }
}

/** The task of a start whose reply was lost spoke (its first agent event): it attached. */
export function remoteStartAttached(sessionId: string): void {
  const start = starts.get(sessionId) ?? [...starts.values()].find(item => item.mirrorId === sessionId);
  if (start?.waiting) start.settle?.();
}

/** Ends a start the viewer cancelled (`remote_cancel_start` answered `cancelled: true`). */
export function cancelledRemoteStart(sessionId: string): void {
  const start = starts.get(sessionId);
  if (start?.cancelling) start.settle?.(new Error('Start cancelled.'));
}

export function clearRemoteStart(sessionId: string): void {
  const start = starts.get(sessionId);
  if (start && starts.delete(sessionId)) { start.settle?.(new Error('Start cancelled.')); syncRemoteStartStrip(); }
}

document.addEventListener('click', event => {
  const button = (event.target as Element | null)?.closest?.<HTMLElement>('[data-remote-start]');
  const id = document.querySelector<HTMLTextAreaElement>('#prompt')?.dataset.sessionId;
  if (!button || !id) return;
  event.preventDefault(); event.stopPropagation();
  const start = starts.get(id);
  // The start ends with its failure's frame, which replaces the strip; the prompt comes back to the box.
  if (button.dataset.remoteStart === 'give-up') { start?.giveUp?.(); document.querySelector<HTMLElement>('#prompt')?.focus({ preventScroll: true }); return; }
  clearRemoteStart(id);
  if (button.dataset.remoteStart !== 'retry') return;
  if (start?.retry) start.retry();
  else document.querySelector<HTMLFormElement>('#composer')?.requestSubmit();
});
