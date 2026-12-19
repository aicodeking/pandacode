import { launchComputerStatus } from './app-mentions';
import './computer-use.css';
import { call, subscribe } from './bridge';
import { escape, icon, isImeKey } from './dom';
import { errorText } from './error-text';
import { NATIVE_TIMEOUT_SLACK_MS, SWAP_GUARD_MS, TIMED_OUT_MS, countdownHtml, isolate, noLongerPending, paintCountdown, withDeadline } from './computer-approval';

/** `computer-handoff` event: an agent asks the user to take over (sign in, solve a CAPTCHA…) (docs/computer-use.md). */
export type ComputerHandoffRequest = { id: string; sessionId: string; taskTitle?: string; app?: string; reason: string; agent?: string; expiresAt?: number };
type Pending = ComputerHandoffRequest & { expiresAt: number };
/** Native gives up after 280 s, inside the 300 s an idle MCP call survives (assumed when an older build sends no `expiresAt`). */
const EXPIRES_MS = 280_000;
/** "Can’t do it" ends the wait: native tells the agent the user did not finish (src-tauri/src/computer/handoff.rs). */
const CANT_HELP = 'Tells the agent you couldn’t finish this step.';
const agentName = (request: ComputerHandoffRequest) => request.agent?.trim() || 'The agent';
/** Moves focus into the panel and back out, like the toast's F6 (which wins while a toast shows). */
const SHORTCUT = 'F6';
/** Where focus goes when the panel loses it and nothing was recorded. */
const COMPOSER = '#prompt';

const listen = subscribe as (name: string, callback: (event: unknown) => void) => Promise<() => void>;

function valid(event: unknown): event is ComputerHandoffRequest {
  const value = event as Partial<ComputerHandoffRequest> | null;
  return Boolean(value) && typeof value!.id === 'string' && !!value!.id && typeof value!.sessionId === 'string' && typeof value!.reason === 'string';
}

/** The line under the title: task, app, and how many more requests wait. Plain text, names isolated. */
const detail = (request: ComputerHandoffRequest, task: string, waiting: number) =>
  [isolate(task), isolate(request.app ?? ''), waiting ? `${waiting} more waiting` : ''].filter(Boolean).join(' · ');

function requestHtml(request: ComputerHandoffRequest, line: string): string {
  const agent = escape(agentName(request));
  // The agent's name and reason are its own text: isolated so a right-to-left one keeps the line in order.
  const named = `<bdi>${agent}</bdi>`;
  return `<div class="computer-approval-glass computer-handoff-glass" aria-hidden="true"></div>
    <button type="button" class="computer-handoff-chip" data-handoff="expand" aria-expanded="false" aria-label="${agent} needs you. Show the request" aria-keyshortcuts="${SHORTCUT}"><span class="computer-handoff-chip-dot" aria-hidden="true"></span><span aria-hidden="true">${named} needs you</span><span class="computer-handoff-chip-clock" aria-hidden="true"></span></button>
    <div class="computer-handoff-body"><div class="dialog-heading"><h2 id="computer-handoff-title">${named} needs you</h2><button type="button" class="icon-button computer-handoff-collapse" data-handoff="collapse" aria-expanded="true" aria-label="Collapse" data-tip="Collapse">${icon('minimize')}</button></div>
    <p class="dialog-description" id="computer-handoff-detail">${escape(line)}</p>
    <p class="computer-handoff-reason" id="computer-handoff-reason"><span class="computer-handoff-reason-label">Its stated reason: </span><q dir="auto">${escape(request.reason)}</q></p>
    ${countdownHtml('computer-handoff-countdown')}
    <p class="computer-approval-note">It waits while you work${request.app ? ` in <bdi>${escape(request.app)}</bdi>` : ''}. Hand back when you’re done.</p>
    <p class="settings-embed-error computer-handoff-error" role="alert" hidden></p>
    <div class="dialog-footer computer-approval-actions"><button type="button" class="secondary-button" data-done="false" data-tip="${CANT_HELP}" aria-description="${CANT_HELP}">Can’t do it</button><button type="button" class="primary-button" data-done="true" aria-keyshortcuts="${SHORTCUT}">Done — hand back</button></div></div>`;
}

/** Gap between the panel and what it docks against. */
const GAP = 12;
/** The shortest the panel gets before it scrolls. */
const MIN_PANEL_H = 120;
/** The narrowest the panel gets to stay beside the action dock; narrower, it stays below the dock instead. */
const MIN_PANEL_W = 280;
const visible = (element: Element | null): DOMRect | null => {
  const rect = element?.getBoundingClientRect();
  return rect && rect.width > 0 && rect.height > 0 ? rect : null;
};

/** Listens for `computer-handoff` for the app's lifetime and shows one request at a time in a non-modal glass panel,
 *  so PandaCode and every other app stay usable while the user does the step. The panel docks at the bottom left of
 *  the conversation, above the composer, and collapses to a chip (agent and countdown); in Settings it shows only the
 *  chip, at the foot of the section list, until the user opens it. Native settles a request (280 s timeout, task
 *  stop, stop hotkey) with `computer-handoff-done`. */
export function installComputerHandoff(taskTitle: (sessionId: string) => string | undefined): () => void {
  const dialog = document.createElement('dialog');
  dialog.className = 'computer-handoff';
  dialog.setAttribute('aria-labelledby', 'computer-handoff-title');
  dialog.setAttribute('aria-describedby', 'computer-handoff-reason');
  // Focus parks on the panel itself while its buttons are off (answering, timed out), so it never drops to the page.
  dialog.tabIndex = -1;
  // New requests are announced here, outside the panel, so a screen reader hears them while focus stays put.
  const live = document.createElement('p');
  live.className = 'sr-only computer-handoff-live';
  live.setAttribute('aria-live', 'polite');
  document.body.append(dialog, live);
  let queue: Pending[] = [];
  /** Queue length last shown, so only a newly queued request is announced. */
  let waitingAnnounced = 0;
  /** The shown request ran out of time: it stays up, saying so, until `TIMED_OUT_MS` passes. */
  let expired = '', expiredTimer = 0, ticker = 0;
  /** A failed answer's message, kept with the request it belongs to. */
  const errors = new Map<string, string>();
  /** The id whose answer is in flight ('' when none). */
  let answering = '', shown = '';
  /** The request that replaced an answered one: its buttons stay off for `SWAP_GUARD_MS`, so a double click or held
   *  Enter aimed at the last one cannot answer it. */
  let guarded = '', guardTimer = 0;
  /** The user collapsed the panel; `settingsOpened` is a chip opened by hand in Settings, forgotten when Settings closes. */
  let collapsed = false, settingsOpened = false, inSettings = false;
  /** Where focus was before it entered the panel; it goes back there (else the composer) when the panel closes. */
  let returnTo: HTMLElement | null = null;
  /** Called before buttons are disabled: a disabled button drops focus to the page. */
  const holdFocus = () => { if (dialog.contains(document.activeElement)) dialog.focus({ preventScroll: true }); };
  const setButtons = (disabled: boolean) => dialog.querySelectorAll('button').forEach(button => { button.disabled = disabled; });
  function guard(id: string): void {
    clearTimeout(guardTimer);
    guarded = id; holdFocus(); setButtons(true);
    guardTimer = window.setTimeout(() => {
      guarded = '';
      if (shown !== id) return;
      if (expired !== id && !answering) setButtons(false);
      // After a swap focus lands on the "no" answer, so a held Enter can't hand back a step nobody did.
      if (document.activeElement === dialog) dialog.querySelector<HTMLElement>(dialog.hasAttribute('data-chip') ? '.computer-handoff-chip' : '[data-done="false"]')?.focus();
    }, SWAP_GUARD_MS);
  }
  function goBack(): void {
    const target = returnTo;
    returnTo = null;
    for (const element of [target, document.querySelector<HTMLElement>(COMPOSER)]) {
      if (!element?.isConnected || dialog.contains(element)) continue;
      element.focus({ preventScroll: true });
      if (document.activeElement === element) return;
    }
  }
  /** Places the panel (or chip) and decides which of the two shows. Runs on show, every tick, resize and Settings toggles. */
  function place(): void {
    if (!dialog.open) return;
    // Settings may be open before its section list has laid out: assume a left column until it has.
    const page = document.querySelector('#settings-page:not([hidden])');
    const nav = page ? visible(page.querySelector('.settings-nav')) ?? new DOMRect(0, 0, 220, innerHeight) : null;
    if (!!nav !== inSettings) { inSettings = !!nav; settingsOpened = false; }
    const chip = nav ? !settingsOpened : collapsed;
    const wasChip = dialog.hasAttribute('data-chip');
    dialog.toggleAttribute('data-chip', chip);
    const pane = nav ?? visible(document.querySelector('.conversation-pane')) ?? visible(document.querySelector('.main-pane')) ?? new DOMRect(0, 0, innerWidth, innerHeight);
    const composer = nav ? null : visible(document.querySelector('.conversation-pane #composer-area'));
    const floor = Math.min(composer?.top ?? pane.bottom, pane.bottom) - GAP;
    const left = pane.left + (nav ? 8 : GAP);
    dialog.style.left = `${Math.round(left)}px`;
    dialog.style.bottom = `${Math.round(innerHeight - floor)}px`;
    // In Settings an opened panel may grow past the narrow section list; the chip stays inside it.
    let width = nav && !chip ? innerWidth - left - GAP : pane.right - left - (nav ? 8 : GAP);
    let ceiling = pane.top + GAP;
    // The action dock floats at the pane's right edge: in a narrow pane the panel stops short of it, or, with too little
    // room beside it, stays below it (the busy chip moves the same way).
    const dock = nav ? null : visible(document.querySelector('#action-dock'));
    if (dock && dock.left < left + width && dock.bottom > ceiling && dock.top < floor) {
      if (dock.left - GAP - left >= MIN_PANEL_W) width = dock.left - GAP - left; else ceiling = dock.bottom + GAP;
    }
    dialog.style.setProperty('--handoff-max-w', `${Math.max(160, Math.round(width))}px`);
    dialog.style.setProperty('--handoff-max-h', `${Math.max(MIN_PANEL_H, Math.round(floor - ceiling))}px`);
    // Swapping views moves focus to the control that is now there.
    if (wasChip !== chip && dialog.contains(document.activeElement)) focusEntry();
  }
  const focusEntry = () => dialog.querySelector<HTMLElement>(dialog.hasAttribute('data-chip') ? '.computer-handoff-chip' : '[data-done="true"]')?.focus();
  function paintError(): void {
    const message = dialog.querySelector<HTMLElement>('.computer-handoff-error');
    if (!message) return;
    const text = errors.get(shown) ?? '';
    message.textContent = text; message.hidden = !text;
  }

  function show(): void {
    const current = queue[0];
    if (!current) {
      shown = ''; collapsed = false; guarded = ''; clearTimeout(guardTimer); clearInterval(ticker);
      const had = dialog.contains(document.activeElement);
      if (dialog.open) dialog.close();
      if (had || document.activeElement === document.body) goBack(); else returnTo = null;
      return;
    }
    const line = detail(current, current.taskTitle || taskTitle(current.sessionId) || '', queue.length - 1);
    // Only the waiting count changed; keep the buttons (and focus) as they are.
    if (shown === current.id && dialog.open) {
      // Announce only a newly queued request, not one leaving the queue.
      if (queue.length !== waitingAnnounced) live.textContent = queue.length > waitingAnnounced ? `${queue.length - 1} more waiting` : '';
      waitingAnnounced = queue.length;
      dialog.querySelector('#computer-handoff-detail')!.textContent = line;
      return;
    }
    waitingAnnounced = queue.length;
    // A new request opens expanded (unless Settings is showing); the user collapsed only the last one.
    collapsed = false;
    // `show()` focuses the panel's first button, where a keystroke meant for the composer would answer it:
    // focus goes back to wherever it was unless it was already in the panel.
    const before = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const refocus = dialog.contains(before);
    // A request that replaces one on screen is guarded even when focus is elsewhere: WKWebView does not focus a clicked
    // button, so the second click of a double-click could otherwise answer it.
    const replacing = dialog.open && shown !== '';
    shown = current.id;
    dialog.innerHTML = requestHtml(current, line);
    paintError();
    tick();
    if (!dialog.open) { dialog.show(); ticker = window.setInterval(tick, 1000); }
    place();
    // Focus was in the panel, so this request replaces one just answered or timed out: guard it like an approval swap.
    if (refocus) guard(current.id);
    else if (replacing) { guard(current.id); if (before && before !== document.body) before.focus({ preventScroll: true }); }
    else if (before && before !== document.body) before.focus({ preventScroll: true });
    else if (dialog.contains(document.activeElement)) (document.activeElement as HTMLElement).blur();
    // A toast with buttons takes F6 first (toast-keys.ts), so the hint is only given when F6 reaches the panel.
    const hint = document.querySelector('#toast:not([hidden]) button') ? '' : ` Press ${SHORTCUT} to answer.`;
    const reason = current.reason.trim();
    live.textContent = `${agentName(current)} needs you: ${reason}${/[.!?…]$/.test(reason) ? '' : '.'}${hint}`;
  }
  function drop(id: string): void {
    queue = queue.filter(request => request.id !== id); errors.delete(id);
    if (expired === id) { expired = ''; clearTimeout(expiredTimer); }
    show();
  }
  /** Updates the countdown; at zero the request shows "Timed out" with its buttons off, then goes. */
  function tick(): void {
    const current = queue[0];
    // An answer in flight is settled by native, not timed out here.
    if (current && shown === current.id && expired !== current.id && paintCountdown(dialog, current.expiresAt) === 0 && answering !== current.id) expire(current.id);
    const clock = dialog.querySelector('.computer-handoff-chip-clock'), source = dialog.querySelector('.computer-countdown-clock');
    if (clock && source) clock.textContent = expired === shown ? 'Timed out' : (source.textContent ?? '').replace(/ left$/, '');
    place();
  }
  function expire(id: string): void {
    expired = id;
    errors.set(id, 'Timed out. The agent was told it can ask again.'); paintError();
    // The alert sits in the body, which a chip hides: the chip's name and the live region say it instead (its clock
    // already shows "Timed out").
    const request = queue.find(item => item.id === id);
    const chip = dialog.querySelector('.computer-handoff-chip');
    if (request && chip) {
      const text = `${agentName(request)}’s request timed out`;
      chip.setAttribute('aria-label', text);
      if (dialog.hasAttribute('data-chip')) live.textContent = `${text}. The agent was told it can ask again.`;
    }
    holdFocus();
    setButtons(true);
    expiredTimer = window.setTimeout(() => drop(id), TIMED_OUT_MS);
  }
  async function answer(done: boolean): Promise<void> {
    const current = queue[0];
    if (!current || answering || expired === current.id) return;
    answering = current.id;
    let failed = false;
    holdFocus();
    setButtons(true);
    try {
      await call('computer_handoff_answer', { id: current.id, done });
      drop(current.id);
    } catch (error) {
      // Already settled natively (its done event was missed): nothing is left to answer.
      if (noLongerPending(error)) drop(current.id);
      else { failed = true; errors.set(current.id, errorText(error, 'The answer couldn’t be sent. Try again.')); paintError(); }
    } finally {
      answering = '';
      if (expired !== shown && guarded !== shown) setButtons(false);
      // Disabling the clicked button dropped its focus; give it back so a retry is one keypress.
      if (failed && shown === current.id) dialog.querySelector<HTMLElement>(`[data-done="${done}"]`)?.focus();
    }
  }
  function enqueue(event: unknown): void {
    if (!valid(event) || queue.some(request => request.id === event.id)) return;
    queue = [...queue, withDeadline(event, EXPIRES_MS)];
    show();
  }
  const click = (event: Event) => {
    const target = event.target as Element;
    const toggle = target.closest<HTMLButtonElement>('button[data-handoff]');
    if (toggle) {
      const open = toggle.dataset.handoff === 'expand';
      if (inSettings) settingsOpened = open; else collapsed = !open;
      place(); focusEntry();
      return;
    }
    const button = target.closest<HTMLButtonElement>('button[data-done]');
    if (button) void answer(button.dataset.done === 'true');
  };
  // Settings opening or closing, and the window or composer resizing, move the dock.
  const settingsPage = document.querySelector('#settings-page');
  const watch = new MutationObserver(place);
  if (settingsPage) watch.observe(settingsPage, { attributes: true, attributeFilter: ['hidden'] });
  const resized = new ResizeObserver(place);
  resized.observe(document.documentElement);
  const composerArea = document.querySelector('#composer-area');
  if (composerArea) resized.observe(composerArea);
  // Escape must not stop a task by accident; the panel stays until answered or settled natively.
  const cancel = (event: Event) => event.preventDefault();
  const focusin = (event: FocusEvent) => {
    const from = event.relatedTarget;
    if (from instanceof HTMLElement && !dialog.contains(from) && from !== document.body) returnTo = from;
  };
  // F6 jumps into the panel (expanding nothing: a chip is focused as a chip) and back out, only while the panel shows.
  // The toast takes it first, in the capture phase, while it shows; and when focus cannot enter the panel (a modal
  // dialog makes it inert) F6 is left alone for whoever else owns it.
  const keydown = (event: KeyboardEvent) => {
    if (event.key !== SHORTCUT || event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey || isImeKey(event) || !dialog.open) return;
    if (dialog.contains(document.activeElement)) { event.preventDefault(); goBack(); return; }
    const from = document.activeElement instanceof HTMLElement && document.activeElement !== document.body ? document.activeElement : null;
    focusEntry();
    if (!dialog.contains(document.activeElement)) return;
    event.preventDefault();
    returnTo = from;
  };
  dialog.addEventListener('click', click);
  dialog.addEventListener('cancel', cancel);
  dialog.addEventListener('focusin', focusin);
  document.addEventListener('keydown', keydown);
  // Native's own timeout lands about when the countdown ends: show it timed out rather than vanishing. Native also sends
  // it for the user's own answer, before the command returns: that one closes quietly.
  const settled = (event: unknown) => {
    const id = (event as { id?: unknown } | null)?.id;
    if (typeof id !== 'string' || expired === id) return;
    if (shown === id && answering !== id && queue[0] && queue[0].expiresAt - Date.now() < NATIVE_TIMEOUT_SLACK_MS) expire(id); else drop(id);
  };
  const unlisten: (() => void)[] = [];
  let disposed = false;
  // After a reload (or an event sent before this chunk loaded) no event shows a waiting handoff: native lists them in
  // `computer_status().handoffs`. Events are held until that list is applied and replayed on top (as for approvals).
  let early: (() => void)[] | null = [];
  const held = (callback: (event: unknown) => void) => (event: unknown) => { if (early) early.push(() => callback(event)); else callback(event); };
  const listening = ([['computer-handoff', enqueue], ['computer-handoff-done', settled]] as const).map(([name, callback]) =>
    listen(name, held(callback)).then(stop => { if (disposed) stop(); else unlisten.push(stop); })
      .catch(error => console.warn('Computer use handoffs unavailable.', error)));
  void launchComputerStatus<{ handoffs?: unknown }>(Promise.all(listening)).then(status => {
    if (!disposed && Array.isArray(status?.handoffs)) status.handoffs.forEach(enqueue);
  }).catch(error => console.warn('Computer use handoffs: status unavailable.', error)).finally(() => {
    const replay = early ?? [];
    early = null;
    if (!disposed) replay.forEach(run => run());
  });
  return () => {
    disposed = true; unlisten.forEach(stop => stop());
    clearInterval(ticker); clearTimeout(expiredTimer); clearTimeout(guardTimer);
    watch.disconnect(); resized.disconnect();
    dialog.removeEventListener('click', click);
    dialog.removeEventListener('cancel', cancel);
    dialog.removeEventListener('focusin', focusin);
    document.removeEventListener('keydown', keydown);
    dialog.remove(); live.remove();
  };
}
