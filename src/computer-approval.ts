import { launchComputerStatus } from './app-mentions';
import './computer-use.css';
import { call, subscribe } from './bridge';
import { escape, icon, isImeKey } from './dom';
import { errorText } from './error-text';
import type { ComputerHotkey, ComputerStatus } from './computer-settings';
import { STOP_HELP, STOP_LATCH_TEXT } from './computer-busy-text.ts';

/** `computer-approval` event: an agent's first use of an app this task (docs/computer-use.md). */
/** `scope`: "view" asks to read the app only (snapshot); "act" (the default for older builds) to use it. */
export type ComputerScope = 'view' | 'act';
export type ComputerApprovalRequest = { id: string; sessionId: string; taskTitle?: string; app: string; bundleId: string; agent?: string; expiresAt?: number; scope?: ComputerScope; afterStop?: boolean; purpose?: string | null };
export type ComputerDecision = 'once' | 'session' | 'always' | 'deny';

/** Native denies an unanswered request at `expiresAt` (120 s; assumed when an older build sends none) and emits
 *  `computer-approval-done`; the prompt also shows it timed out then on its own, in case that event is missed. */
const EXPIRES_MS = 120_000;
/** How long a timed-out request stays up, saying so, before the next one (or nothing) replaces it. */
export const TIMED_OUT_MS = 2500;
/** A native settle this close to the deadline is the timeout itself. */
export const NATIVE_TIMEOUT_SLACK_MS = 1500;
/** When a request shows (first, or replacing the last one) its buttons stay off this long and focus waits on the body,
 *  so a click aimed at the last one, or keys typed into the composer as it opens, cannot answer it. */
export const SWAP_GUARD_MS = 400;
/** Longest an opening prompt waits for an IME composition to end before it shows anyway. */
export const COMPOSE_WAIT_MS = 10_000;
/** An "Always allow" whose save failed still applies to this task; native rejects with why and sends no
 *  `computer-approval-done`, so the prompt holds this long to say so, then settles the request itself. */
const SAVE_FAILED_MS = 5000;

/** Remaining-time line shared with the handoff panel: a ticking visual clock hidden from screen readers, plus
 *  coarse text that changes only a few times, so it is not re-read every second. */
export const countdownHtml = (className: string) =>
  `<p class="computer-countdown ${className}"><span class="computer-countdown-clock" aria-hidden="true"></span><span class="sr-only computer-countdown-text"></span></p>`;
/** Rounds down, so the spoken time never promises more than is left. */
const spoken = (seconds: number) => seconds >= 120 ? `About ${Math.floor(seconds / 60)} minutes left to answer.` : seconds > 30 ? 'About a minute left to answer.' : 'Less than 30 seconds left to answer.';
/** Paints the countdown in `root` and returns the seconds left (0 once expired). */
export function paintCountdown(root: ParentNode, expiresAt: number): number {
  const left = Math.max(0, Math.ceil((expiresAt - Date.now()) / 1000));
  const clock = root.querySelector('.computer-countdown-clock'), text = root.querySelector('.computer-countdown-text');
  const visual = `${Math.floor(left / 60)}:${String(left % 60).padStart(2, '0')} left`;
  if (clock && clock.textContent !== visual) clock.textContent = visual;
  if (text && text.textContent !== spoken(left)) text.textContent = spoken(left);
  return left;
}
/** Requests keep their own deadline; older native builds send none. */
/** Native rejects an answer to a request it already settled (timed out, answered elsewhere) with this. */
export const noLongerPending = (error: unknown) => /no longer pending/i.test(errorText(error, ''));
export const withDeadline = <T extends { expiresAt?: number }>(request: T, fallbackMs: number): T & { expiresAt: number } =>
  ({ ...request, expiresAt: typeof request.expiresAt === 'number' && Number.isFinite(request.expiresAt) ? request.expiresAt : Date.now() + fallbackMs });
/** Widest scope first as a quiet button on the left; then Deny (focused once the open guard ends), Allow once and the primary task allow. */
const ALWAYS_HINT = 'In every task. Still asks when you’re away.';
/** After a stop native still saves the app, but it is used only once computer use is turned back on. */
const ALWAYS_PAUSED_HINT = 'Saves the app now. It takes effect after you turn computer use off and on, or restart PandaCode.';
const DECISIONS: { decision: ComputerDecision; label: string; kind: string }[] = [
  { decision: 'always', label: 'Always allow', kind: 'secondary-button computer-approval-always' },
  { decision: 'deny', label: 'Deny', kind: 'secondary-button' },
  { decision: 'once', label: 'Allow once', kind: 'secondary-button' },
  { decision: 'session', label: 'Allow for this task', kind: 'primary-button' },
];
const listen = subscribe as (name: string, callback: (event: unknown) => void) => Promise<() => void>;

function valid(event: unknown): event is ComputerApprovalRequest {
  const value = event as Partial<ComputerApprovalRequest> | null;
  return Boolean(value) && typeof value!.id === 'string' && !!value!.id && typeof value!.app === 'string' && typeof value!.sessionId === 'string';
}

/** First-strong isolates around a name in a plain-text line, so an RTL name doesn't reorder the words around it. */
export const isolate = (name: string) => name.trim() ? `\u2068${name.trim()}\u2069` : '';
/** The line under the title: task, and how many more requests wait (the bundle id has its own line under the app). */
function detail(task: string, waiting: number): string {
  return [isolate(task), waiting ? `${waiting} more waiting` : ''].filter(Boolean).join(' · ');
}

/** The stop sentence, only while the hotkey is registered (its label comes from `computer_status`). */
const stopText = (hotkey: ComputerHotkey | undefined) => hotkey?.registered ? ` ${hotkey.label || '⌃⌥⌘⎋'} stops it.` : '';
/** Shown while `computer_status` reports no Accessibility access: native cannot read or act in the app until it is granted. */
export const ACCESS_TEXT = 'PandaCode doesn’t have Accessibility access yet, so Allow is off until you grant it in System Settings.';
const accessHtml = (missing: boolean) =>
  `<p class="computer-approval-access" id="computer-approval-access"${missing ? '' : ' hidden'}><span class="computer-permission-icon" data-state-tone="near" aria-hidden="true">${icon('alert')}</span><span>${ACCESS_TEXT}</span><button type="button" class="secondary-button computer-approval-grant">Open System Settings</button></p>`;

/** The agent's stated purpose (native `approval::purpose` cleans it): shown as the agent's words, never PandaCode's.
 *  The title already names the agent; a long purpose is cut with "…" on screen, and the whole of it is in the tooltip
 *  and in a screen-reader-only copy (the cut one is hidden from assistive tech, so it is read once, whole). */
const MAX_PURPOSE = 120;
export function purposeHtml(purpose: unknown): string {
  const full = typeof purpose === 'string' ? purpose.trim() : '';
  if (!full) return '';
  const chars = [...full];
  const cut = chars.length > MAX_PURPOSE;
  const text = cut ? `${chars.slice(0, MAX_PURPOSE - 1).join('').trimEnd()}…` : full;
  const quote = cut ? `<q dir="auto" aria-hidden="true">${escape(text)}</q><span class="sr-only" dir="auto">“${escape(full)}”</span>` : `<q dir="auto">${escape(text)}</q>`;
  return `<p class="computer-approval-purpose" id="computer-approval-purpose"${cut ? ` data-tip="${escape(full)}"` : ''}>Its stated reason: ${quote}</p>`;
}

function requestHtml(request: ComputerApprovalRequest, line: string, hotkey: ComputerHotkey | undefined, noAccess: boolean): string {
  // Names come from the agent and the app: <bdi> keeps a right-to-left name from reordering the sentence around it.
  const app = `<bdi>${escape(request.app || request.bundleId || 'this app')}</bdi>`;
  const agent = `<bdi>${escape(request.agent?.trim() || 'The agent')}</bdi>`;
  const view = request.scope === 'view';
  const hint = request.afterStop ? ALWAYS_PAUSED_HINT : ALWAYS_HINT;
  const can = view ? `It can read windows in ${app}, but not click or type in them.` : `It can read windows in ${app} and click, type and scroll in them, without moving your pointer.`;
  return `<div class="computer-approval-glass" aria-hidden="true"></div>
    <div class="dialog-heading"><h2 id="computer-approval-title">${agent} wants to ${view ? 'read' : 'use'} ${app}</h2></div>
    <p class="dialog-description" id="computer-approval-detail">${escape(line)}</p>
    ${request.bundleId ? `<p class="computer-approval-bundle" id="computer-approval-bundle"><span class="sr-only">App ID: </span>${escape(request.bundleId)}</p>` : ''}
    ${purposeHtml(request.purpose)}
    ${countdownHtml('computer-approval-countdown')}
    <p class="computer-approval-note"><span id="computer-approval-can">${can}</span><span class="computer-approval-stop">${escape(stopText(hotkey))}</span></p>
    ${request.afterStop ? `<p class="computer-approval-paused" id="computer-approval-paused">${STOP_LATCH_TEXT}</p>` : ''}
    ${accessHtml(noAccess)}
    <p class="settings-embed-error computer-approval-error" role="alert" hidden></p>
    <div class="dialog-footer computer-approval-actions">${DECISIONS.map(({ decision, label, kind }) => `<button type="button" class="${kind}" data-decision="${decision}"${decision === 'always' ? ` data-tip="${hint}" aria-description="${hint}"` : ''}>${label}</button>`).join('')}<button type="button" class="secondary-button computer-approval-stop-all" aria-label="Stop all computer actions" aria-describedby="computer-approval-stop-help" data-tip="${STOP_HELP}">Stop all</button><span id="computer-approval-stop-help" class="sr-only">${STOP_HELP}</span></div>`;
}

/** Listens for `computer-approval` for the app's lifetime and asks one request at a time in its own modal glass
 *  dialog (not the shared `#dialog`, which may hold something else). `taskTitle` resolves a session's title when
 *  the event carries none. */
export function installComputerApproval(taskTitle: (sessionId: string) => string | undefined): () => void {
  const dialog = document.createElement('dialog');
  dialog.className = 'computer-approval';
  dialog.setAttribute('aria-labelledby', 'computer-approval-title');
  // The purpose and the paused note exist only when sent; a missing id is skipped. The access warning is named only while it shows
  // (a hidden element named by id would still be read).
  const describe = (noAccess: boolean) => dialog.setAttribute('aria-describedby', `computer-approval-purpose computer-approval-can computer-approval-paused${noAccess ? ' computer-approval-access' : ''} computer-approval-bundle`);
  describe(false);
  dialog.innerHTML = '<div class="computer-approval-body" tabindex="-1"></div><p class="sr-only computer-approval-live" aria-live="polite"></p>';
  const body = dialog.querySelector<HTMLElement>('.computer-approval-body')!;
  const live = dialog.querySelector<HTMLElement>('.computer-approval-live')!;
  document.body.append(dialog);
  let queue: (ComputerApprovalRequest & { expiresAt: number })[] = [];
  /** The shown request ran out of time: it stays up, saying so, until `TIMED_OUT_MS` passes. */
  let expired = '', expiredTimer = 0, ticker = 0;
  /** A failed answer's message, kept with the request it belongs to. */
  const errors = new Map<string, string>();
  /** The id whose answer is in flight ('' when none). */
  let answering = '', shown = '';
  /** Queue length last shown, so only a newly queued request is announced. */
  let waitingAnnounced = 0;
  /** `guarded` is the request whose buttons are off for `SWAP_GUARD_MS` (`swapGuard`: it replaced another, rather than
   *  opening the dialog); `queuedDeny` is an Escape pressed while a deny was in flight, applied to the next request once
   *  its guard ends. */
  let guarded = '', guardTimer = 0, swapGuard = false, queuedDeny = false, inFlight: ComputerDecision | '' = '';
  /** Without Accessibility access an allow can't work: the allow buttons stay off (Deny and Stop still work). */
  const allowOff = (button: HTMLButtonElement) => noAccess && !!button.dataset.decision && button.dataset.decision !== 'deny';
  const setButtons = (disabled: boolean) => body.querySelectorAll('button').forEach(button => { button.disabled = disabled || allowOff(button); });
  function guard(id: string, swap: boolean): void {
    clearTimeout(guardTimer);
    guarded = id; swapGuard = swap; setButtons(true);
    // The removed button held focus and a disabled one cannot: hold it on the body until the buttons come back.
    body.focus();
    guardTimer = window.setTimeout(() => {
      guarded = '';
      if (shown !== id) return;
      if (expired !== id && !answering) setButtons(false);
      if (queuedDeny) { queuedDeny = false; void answer('deny'); return; }
      if (!typed && document.activeElement === body) body.querySelector<HTMLElement>('[data-decision="deny"]')?.focus();
    }, SWAP_GUARD_MS);
  }
  /** An IME composition is in progress somewhere on the page; `composeTimer` caps the wait for it. */
  let composing = false, composeTimer = 0;
  const composeStart = () => { composing = true; };
  const composeEnd = () => {
    composing = false;
    if (composeTimer) { clearTimeout(composeTimer); composeTimer = 0; show(); }
  };
  document.addEventListener('compositionstart', composeStart, true);
  document.addEventListener('compositionend', composeEnd, true);
  /** The text field that had focus when the prompt opened; see `forwardTyping`. */
  let typingInto: HTMLTextAreaElement | HTMLInputElement | null = null;
  /** A text field (the composer) had focus at open, or a key was passed through to it: focus then never moves to Deny
   *  on a timer, so a pause in typing can't turn the next Space into a Deny (Tab, click or arrows still reach it). */
  let typed = false;
  let hotkey: ComputerHotkey | undefined, hotkeyLoaded = false, noAccess = false;
  /** Reads the stop hotkey and Accessibility state once (and again on `computer-changed`); the shown prompt updates in place. */
  function loadHotkey(): void {
    hotkeyLoaded = true;
    call<ComputerStatus>('computer_status').then(status => {
      hotkey = status.hotkey;
      noAccess = status.supported !== false && status.accessibility === false;
      const stop = dialog.querySelector('.computer-approval-stop');
      if (stop) stop.textContent = stopText(hotkey);
      const access = dialog.querySelector<HTMLElement>('.computer-approval-access');
      if (access) access.hidden = !noAccess;
      describe(noAccess);
      if (shown && guarded !== shown && expired !== shown && !answering) setButtons(false);
    }).catch(error => { hotkeyLoaded = false; console.warn('Computer use status unavailable.', error); });
  }
  function paintError(): void {
    const message = dialog.querySelector<HTMLElement>('.computer-approval-error');
    if (!message) return;
    const text = errors.get(shown) ?? '';
    message.textContent = text; message.hidden = !text;
  }

  function show(): void {
    const current = queue[0];
    if (!current) { clearTimeout(composeTimer); composeTimer = 0; shown = ''; queuedDeny = false; guarded = ''; clearTimeout(guardTimer); clearInterval(ticker); if (dialog.open) dialog.close(); return; }
    const line = detail(current.taskTitle || taskTitle(current.sessionId) || '', queue.length - 1);
    // A request arriving behind the shown one only updates the count, so focus stays put.
    if (shown === current.id && dialog.open) {
      const before = dialog.querySelector('#computer-approval-detail')!;
      if (queue.length !== waitingAnnounced) live.textContent = queue.length > waitingAnnounced ? `${queue.length - 1} more waiting` : '';
      waitingAnnounced = queue.length;
      before.textContent = line;
      return;
    }
    // An IME composition would lose its keys to the modal: open once it ends (or after COMPOSE_WAIT_MS anyway).
    if (!dialog.open && (composing || (document.activeElement as { isComposing?: boolean } | null)?.isComposing)) {
      if (!composeTimer) composeTimer = window.setTimeout(() => { composeTimer = 0; composing = false; show(); }, COMPOSE_WAIT_MS);
      return;
    }
    waitingAnnounced = queue.length;
    // The next queued request replaces the content: focus goes back to Deny and the new question is announced.
    const next = dialog.open;
    shown = current.id;
    body.innerHTML = requestHtml(current, line, hotkey, noAccess);
    describe(noAccess);
    paintError();
    tick();
    if (!next) {
      const typing = document.activeElement;
      typingInto = typing instanceof HTMLTextAreaElement || (typing instanceof HTMLInputElement && typing.type === 'text') ? typing : null;
      typed = !!typingInto;
      live.textContent = ''; dialog.showModal(); ticker = window.setInterval(tick, 1000); guard(current.id, false); return; }
    live.textContent = `Next request: ${dialog.querySelector('#computer-approval-title')!.textContent}`;
    guard(current.id, true);
  }
  function drop(id: string): void {
    errors.delete(id);
    if (expired === id) { expired = ''; clearTimeout(expiredTimer); }
    queue = queue.filter(request => request.id !== id);
    show();
  }
  /** Updates the countdown; at zero the request shows "Timed out" with its buttons off, then goes. */
  function tick(): void {
    const current = queue[0];
    if (!current || shown !== current.id || expired === current.id) return;
    // An answer in flight is settled by native, not timed out here.
    if (paintCountdown(body, current.expiresAt) > 0 || answering === current.id) return;
    expire(current.id);
  }
  const expire = (id: string) => hold(id, 'Timed out. The agent was told the request timed out.', TIMED_OUT_MS);
  /** Keeps a settled request up, buttons off, saying why, for `ms`. */
  function hold(id: string, message: string, ms: number): void {
    expired = id;
    errors.set(id, message); paintError();
    if (body.contains(document.activeElement)) body.focus();
    setButtons(true);
    clearTimeout(expiredTimer);
    expiredTimer = window.setTimeout(() => drop(id), ms);
  }
  async function answer(decision: ComputerDecision): Promise<void> {
    const current = queue[0];
    if (!current || answering || expired === current.id) return;
    answering = current.id; inFlight = decision;
    let failed = false;
    // A disabled button drops focus to the page; keep it in the dialog so Escape still reaches it.
    if (body.contains(document.activeElement)) body.focus();
    dialog.querySelectorAll('button').forEach(button => { button.disabled = true; });
    try {
      await call('computer_approval_answer', { id: current.id, decision });
      drop(current.id);
    } catch (error) {
      // Already settled natively (its done event was missed) or a failed deny, which changes nothing: an unanswered
      // request is denied natively anyway. Either way there is nothing left to answer.
      if (decision === 'deny' || noLongerPending(error)) drop(current.id);
      // A failed "always" save: native already applied the allow and settles nothing more, so hold its message, then go.
      else if (decision === 'always') hold(current.id, errorText(error, 'Allowed for this task, but not remembered.'), SAVE_FAILED_MS);
      else { failed = true; errors.set(current.id, errorText(error, 'The answer couldn’t be sent. Try again.')); paintError(); }
    } finally {
      answering = ''; inFlight = '';
      if (expired !== shown && guarded !== shown) setButtons(false);
      // Disabling the clicked button dropped its focus; give it back so a retry is one keypress.
      if (failed && shown === current.id) body.querySelector<HTMLElement>(`[data-decision="${decision}"]`)?.focus();
    }
  }
  function enqueue(event: unknown): void {
    if (!valid(event) || queue.some(request => request.id === event.id)) return;
    if (!hotkeyLoaded) loadHotkey();
    queue = [...queue, withDeadline(event, EXPIRES_MS)];
    show();
  }
  const click = (event: Event) => {
    // Opens System Settings at Accessibility (the Settings card's Grant): never answers the request.
    const grant = (event.target as Element).closest<HTMLButtonElement>('.computer-approval-grant');
    if (grant) { void openAccess(grant); return; }
    // The modal makes the busy chip's Stop inert, so the prompt offers the same stop.
    const stopAll = (event.target as Element).closest<HTMLButtonElement>('.computer-approval-stop-all');
    if (stopAll) { void stopComputer(stopAll); return; }
    const button = (event.target as Element).closest<HTMLButtonElement>('button[data-decision]');
    if (button) void answer(button.dataset.decision as ComputerDecision);
  };
  // Escape denies; the dialog closes itself once the queue is empty. A second Escape while a deny is still being sent
  // is kept for the next request (if one follows) rather than lost; one pressed during the swap guard waits for it too.
  const cancel = (event: Event) => {
    event.preventDefault();
    deny();
  };
  // Escape is taken on keydown: after one cancelled `cancel`, Chrome's close watcher closes the dialog on the next
  // Escape without asking, which would hide requests still waiting.
  const keydown = (event: KeyboardEvent) => {
    // Tab from the parked body (typing was going on) goes to Deny, never to Always allow or Stop all; during the guard it stays put.
    if (event.key === 'Tab' && document.activeElement === body && !isImeKey(event)) {
      event.preventDefault();
      body.querySelector<HTMLButtonElement>('[data-decision="deny"]:not(:disabled)')?.focus();
      return;
    }
    if (forwardTyping(event)) return;
    if (event.key !== 'Escape' || isImeKey(event)) return;
    event.preventDefault();
    deny();
  };
  /** Typing that was going on when the prompt opened keeps landing in the field it was meant for, and each key
   *  restarts the guard, so it never reaches Deny. Only while the body holds focus (no button chosen yet). */
  function forwardTyping(event: KeyboardEvent): boolean {
    const field = typingInto;
    if (!field?.isConnected || document.activeElement !== body || !shown || event.ctrlKey || event.metaKey || event.altKey || isImeKey(event)) return false;
    if (event.key.length !== 1 && event.key !== 'Backspace') return false;
    event.preventDefault();
    const start = field.selectionStart ?? field.value.length, end = field.selectionEnd ?? start;
    if (event.key !== 'Backspace') field.setRangeText(event.key, start, end, 'end');
    else if (start !== end || start > 0) field.setRangeText('', start === end ? start - 1 : start, end, 'end');
    field.dispatchEvent(new InputEvent('input', { bubbles: true }));
    typed = true;
    guard(shown, swapGuard);
    return true;
  }
  function deny(): void {
    // An Escape as the dialog opens was meant for whatever had focus, not for this request.
    if (guarded && guarded === shown && !swapGuard) return;
    if ((answering && inFlight === 'deny') || (guarded && guarded === shown)) {
      if (queue.length > 1 || guarded) { queuedDeny = true; live.textContent = 'Sending…'; }
      return;
    }
    void answer('deny');
  }
  /** The busy chip's Stop (`computer_stop`); native then settles every open prompt, this one included. */
  async function stopComputer(button: HTMLButtonElement): Promise<void> {
    if (button.disabled) return;
    const id = shown;
    if (body.contains(document.activeElement)) body.focus();
    button.disabled = true;
    try { await call('computer_stop', {}); }
    catch (err) {
      errors.set(id, `Couldn’t stop computer actions: ${errorText(err)}`);
      if (shown === id) paintError();
    } finally {
      if (button.isConnected && shown === id && expired !== id && guarded !== id && !answering) { button.disabled = false; if (document.activeElement === body) button.focus(); }
    }
  }
  async function openAccess(grant: HTMLButtonElement): Promise<void> {
    const error = body.querySelector<HTMLElement>('.computer-approval-error');
    try { await call('computer_request_permission', { kind: 'accessibility' }); }
    catch (err) {
      if (error) { error.textContent = `Couldn’t open System Settings: ${errorText(err)}`; error.hidden = false; }
      grant.focus();
    }
  }
  dialog.addEventListener('click', click);
  dialog.addEventListener('cancel', cancel);
  dialog.addEventListener('keydown', keydown);
  // Native announces no Accessibility grant made in System Settings: like Settings, re-read when the window comes back.
  const focused = () => { if (dialog.open) loadHotkey(); };
  window.addEventListener('focus', focused);
  // `computer-approval-done`: native settled a request (timed out, task stopped, answered elsewhere).
  // Native's own timeout lands about when the countdown ends: show it timed out rather than vanishing. Native also sends
  // it for the user's own answer, before the command returns: that one closes quietly.
  const settled = (event: unknown) => {
    const id = (event as { id?: unknown } | null)?.id;
    if (typeof id !== 'string' || expired === id) return;
    if (shown === id && answering !== id && queue[0] && queue[0].expiresAt - Date.now() < NATIVE_TIMEOUT_SLACK_MS) expire(id); else drop(id);
  };
  const unlisten: (() => void)[] = [];
  let disposed = false;
  const changed = () => { if (hotkeyLoaded) loadHotkey(); };
  // After a reload (or an event sent before this chunk loaded) no event shows an open prompt: native lists them in
  // `computer_status().approvals`. Events are held until that list is applied and replayed on top, so a prompt settled
  // while the call is in flight is dropped again, and one in both is shown once (`enqueue` skips a known id).
  let early: (() => void)[] | null = [];
  const held = (callback: (event: unknown) => void) => (event: unknown) => { if (early) early.push(() => callback(event)); else callback(event); };
  const listening = ([['computer-approval', enqueue], ['computer-approval-done', settled], ['computer-changed', changed]] as const).map(([name, callback]) =>
    listen(name, held(callback)).then(stop => { if (disposed) stop(); else unlisten.push(stop); })
      .catch(error => console.warn('Computer use approvals unavailable.', error)));
  void launchComputerStatus<{ approvals?: unknown }>(Promise.all(listening)).then(status => {
    if (!disposed && Array.isArray(status?.approvals)) status.approvals.forEach(enqueue);
  }).catch(error => console.warn('Computer use approvals: status unavailable.', error)).finally(() => {
    const replay = early ?? [];
    early = null;
    if (!disposed) replay.forEach(run => run());
  });
  return () => {
    disposed = true; unlisten.forEach(stop => stop());
    clearInterval(ticker); clearTimeout(expiredTimer); clearTimeout(guardTimer); clearTimeout(composeTimer);
    document.removeEventListener('compositionstart', composeStart, true);
    document.removeEventListener('compositionend', composeEnd, true);
    dialog.removeEventListener('click', click);
    dialog.removeEventListener('cancel', cancel);
    dialog.removeEventListener('keydown', keydown);
    window.removeEventListener('focus', focused);
    dialog.remove();
  };
}
