import { NO_BROWSE, PREWARM_STREAM_END_MS, afterRequest, afterTyping, decidePrewarm, dwellDelay, type PrewarmBrowse, type PrewarmDecision, type PrewarmResult, type PrewarmTrigger } from './prewarm-policy';
import type { Session } from './types';
import { isImeKey } from './ime-key';

/* Pre-warm: the open Claude thread's agent is started before the message is typed, so it is ready at Enter. A thread
 * that becomes sendable with its prompt shown (opened, created by ⌘N, its run ended, the prompt clicked) asks the
 * native side for a spare at idle priority, after the frame that shows it and before the first keystroke: the CLI
 * starting mid-burst would compete with the webview for the CPU on a small machine, which shows as typing lag.
 * Fallbacks: a paste or the pointer reaching Send warms at once; a keystroke in a thread with no spare asked for (as it
 * is now: model, mode, worktree...) warms at once; a spare that expired while the message is being written (its native
 * TTL) is asked for again at a typing pause of PREWARM_PAUSE_MS, never mid-burst, and a live one is touched at a pause
 * (the same request, which the native side takes as extending it) so a long message keeps one spare. A slash command
 * cancels it. Fire and forget: a build without the command, or a refusal, changes nothing.
 * A switch neither starts nor kills a CLI while the opened thread draws: the opened thread asks for its spare only once
 * it has stayed open its dwell with no typing under way (src/prewarm-policy.ts: longer while browsing, so flicking
 * through threads spawns little), and the left thread's spare is retired then, or by the next warm request, whichever
 * comes first (the native pool keeps one spare). A run that ends warms its thread only once the thread has stayed open
 * PREWARM_STREAM_END_MS after the end (src/prewarm-policy.ts): moving straight on to another thread starts nothing. */
const PREWARM_PAUSE_MS = 600, PREWARM_IDLE_MS = 120, PREWARM_UNAVAILABLE_MS = 30_000;
const PREWARM_SEQ_KEY = 'pandacode.prewarmSeq';
/* Settings → Agents → Warm up Claude ahead of time is on by default. A saved '0' blocks all warm requests.
 * Reduced data (Save-Data, prefers-reduced-data) skips dwell and run-end warm-ups while allowing typing and send
 * intent. Each request names its reason so the native side can prevent dwell and run-end spawns in Low Power Mode. */
const PREWARM_SETTING_KEY = 'pandacode.prewarmClaude';
const PREWARM_SETTING_EVENT = 'pandacode:prewarm-setting';
let prewarmOverride: boolean | undefined;
export const prewarmPersistFailed = (): boolean => prewarmOverride !== undefined;
export function prewarmEnabled(): boolean {
  if (prewarmOverride !== undefined) return prewarmOverride;
  try { return localStorage.getItem(PREWARM_SETTING_KEY) !== '0'; } catch { return true; }
}
export function setPrewarmEnabled(on: boolean): boolean {
  let saved = false;
  try {
    localStorage.setItem(PREWARM_SETTING_KEY, on ? '1' : '0');
    saved = true;
  } catch { /* Keep the user's choice in memory. */ }
  prewarmOverride = saved ? undefined : on;
  window.dispatchEvent(new CustomEvent(PREWARM_SETTING_EVENT, { detail: on }));
  return saved;
}
/** The reader asked the browser to spare data: warming on speculation alone ('dwell', 'stream-end') is skipped. */
function reducedData(): boolean {
  const connection = (navigator as Navigator & { connection?: { saveData?: boolean } }).connection;
  return Boolean(connection?.saveData) || (typeof matchMedia === 'function' && matchMedia('(prefers-reduced-data: reduce)').matches);
}
const SPECULATIVE_REASONS = new Set<PrewarmTrigger>(['dwell', 'stream-end']);

/** How long after a keystroke the reader still counts as typing: streamed patches and the transcript's follow give way. */
export const KEYSTROKE_PRIORITY_MS = 150;

/** What pre-warming reads from the workspace (src/main.ts). */
export interface PrewarmDeps {
  call<T>(command: string, args: Record<string, unknown>): Promise<T>;
  sessionId(): string;
  sessions(): readonly Session[];
  /** The open task (`session()`). */
  session(): Session | undefined;
  /** Whether the task is a pending draft, running, a bot's thread, or a team's: none of these is warmed. */
  isPendingDraft(id: string): boolean;
  isRunning(id: string): boolean;
  botThread(): boolean;
  hasTeam(id: string): boolean;
  /** The named connection a task uses, if any (part of the spare's key). */
  connectionOf(id: string): string | undefined;
  queued(id: string): number;
}

export interface Prewarm {
  /** Asks for the thread's spare. `touch` repeats a live request; `reason` goes to the native side (default 'intent');
   *  false when nothing was sent. */
  prewarmNow(task?: Session, text?: string, touch?: boolean, reason?: PrewarmTrigger): boolean;
  resetPrewarm(): void;
  cancelPrewarm(): void;
  leavePrewarm(): void;
  prewarmAfterDwell(id: string): void;
  prewarmWhenIdle(trigger: PrewarmTrigger): void;
  /** The time of the newest keystroke in the prompt (input-priority streaming). */
  lastKeystrokeAt(): number;
  /** A keystroke routed to the prompt from elsewhere (the caret park). */
  noteTyped(): void;
  /** Forgets typing (a thread switch ends the burst). */
  forgetKeystrokes(): void;
}

const promptField = (): HTMLTextAreaElement | null => document.querySelector<HTMLTextAreaElement>('#prompt');

function conversationVisible(pane: HTMLElement): boolean {
  return !document.hidden && !pane.closest('[hidden],[inert]') && !document.querySelector('dialog[open]')
    && getComputedStyle(pane).visibility === 'visible' && pane.getClientRects().length > 0;
}

function conversationShown(): boolean {
  const pane = document.querySelector<HTMLElement>('.conversation-pane');
  return pane !== null && conversationVisible(pane);
}

/** Wires the document listeners that drive pre-warming and returns its controls. */
export function installPrewarm(deps: PrewarmDeps): Prewarm {
  let prewarmSeq = 0;
  try {
    const saved = Number(sessionStorage.getItem(PREWARM_SEQ_KEY));
    if (Number.isSafeInteger(saved) && saved > 0) prewarmSeq = saved;
  } catch { /* Keep sequencing in memory. */ }
  function nextPrewarmSeq(): number {
    prewarmSeq = Math.max(prewarmSeq + 1, Date.now() * 1000);
    try { sessionStorage.setItem(PREWARM_SEQ_KEY, String(prewarmSeq)); } catch { /* Keep sequencing in memory. */ }
    return prewarmSeq;
  }
  let prewarmTimer: number | undefined;
  let prewarmedDraft: { sessionId: string; key: string; requestedAt: number; deadline?: number; refused?: boolean } | undefined;
  /** Dwell warms and keystrokes since (src/prewarm-policy.ts). */
  let prewarmBrowse: PrewarmBrowse = NO_BROWSE;
  /** The thread the last spare was asked for: once another thread is shown, retired at its dwell or next warm
   *  (retireLeftSpare). Kept apart from prewarmedDraft, which settings and sends reset without killing the spare. */
  let warmedSession: string | undefined;
  let prewarmDwell: { id: string; pane: HTMLElement; observer: MutationObserver; openedAt?: number; timer?: number } | undefined;
  /** A run's end waits its delay before warming (leaving the thread clears it), and when that run ended. */
  let prewarmRunEndTimer: number | undefined, prewarmEndedAt: number | undefined;
  let prewarmIdlePending = false, prewarmIdleEpoch = 0, prewarmIdleTrigger: PrewarmTrigger = 'dwell';
  /** Keystrokes in the prompt, for input-priority streaming (streamFrame): the time of the newest one. */
  let lastKeystrokeAt = -Infinity;

  function prewarmCandidate(s = deps.session()): Session | undefined {
    if (!s || deps.isPendingDraft(s.id) || s.provider !== 'claude' || s.remoteDevice || s.cloud || deps.isRunning(s.id) || deps.botThread() || deps.hasTeam(s.id)) return undefined;
    return s;
  }
  const prewarmKey = (s: Session): string => [
    s.id,
    s.lastPromptAt ?? 0,
    s.projectId,
    s.worktreePath ?? '',
    s.resumeId ?? '',
    s.model || 'default',
    s.mode,
    s.reasoningEffort ?? '',
    s.codexSettings?.serviceTier ?? '',
    deps.connectionOf(s.id) ?? '',
  ].join('\0');
  const prewarmRecent = (key: string): boolean => prewarmedDraft?.key === key && (prewarmedDraft.deadline === undefined || prewarmedDraft.deadline > Date.now());
  function clearScheduledPrewarm(): void {
    window.clearTimeout(prewarmTimer); prewarmTimer = undefined;
  }
  function resetPrewarm(): void {
    clearScheduledPrewarm();
    prewarmedDraft = undefined;
  }
  function prewarmNow(task?: Session, text = promptField()?.value ?? '', touch = false, reason: PrewarmTrigger = 'intent'): boolean {
    if (text.trimStart().startsWith('/')) { cancelPrewarm(); return false; }
    if (!prewarmEnabled() || (SPECULATIVE_REASONS.has(reason) && reducedData())) return false;
    clearScheduledPrewarm();
    const s = prewarmCandidate(task); if (!s) return false;
    const key = prewarmKey(s); if (!touch && prewarmRecent(key)) return false;
    const request: NonNullable<typeof prewarmedDraft> = { sessionId: s.id, key, requestedAt: Date.now() };
    prewarmedDraft = request;
    retireLeftSpare(); warmedSession = s.id;
    void deps.call<PrewarmResult>('prewarm_claude', { sessionId: s.id, seq: nextPrewarmSeq(), reason }).catch(() => 0).then(remainingMs => {
      if (prewarmedDraft !== request) return;
      if (remainingMs === null) { prewarmedDraft = undefined; return; }
      // An unavailable CLI should not get another launch probe on the next keystroke.
      prewarmedDraft = { ...request, deadline: Date.now() + (remainingMs > 0 ? remainingMs : PREWARM_UNAVAILABLE_MS), refused: !(remainingMs > 0) };
    });
    return true;
  }
  /** Whether an eligible thread can warm now. Typing callers check for nonblank text before requesting. */
  function prewarmDecision(trigger: PrewarmTrigger, key: string): PrewarmDecision {
    const mine = prewarmedDraft?.key === key ? prewarmedDraft : undefined;
    return decidePrewarm({ trigger, draft: true, now: Date.now(), keyRequestedAt: mine?.requestedAt, keyAliveUntil: mine?.deadline, keyRefused: mine?.refused, openedAt: prewarmDwell?.openedAt, endedAt: prewarmEndedAt, browse: prewarmBrowse });
  }
  function cancelPrewarm(): void {
    const sessionId = deps.sessionId();
    const armed = prewarmedDraft?.sessionId === sessionId;
    if (warmedSession === sessionId) warmedSession = undefined;
    resetPrewarm();
    if (armed) void deps.call('cancel_prewarm', { sessionId, seq: nextPrewarmSeq() }).catch(() => undefined);
  }
  /** A switch keeps the left thread's spare running: the kill waits for the opened thread's dwell (warmedSession). */
  function leavePrewarm(): void {
    stopDwell();
    window.clearTimeout(prewarmRunEndTimer); prewarmRunEndTimer = undefined; prewarmEndedAt = undefined;
    // An idle warm asked for on the left thread (its dwell, a click in its prompt) would otherwise warm this one early.
    prewarmIdlePending = false; prewarmIdleEpoch++;
    resetPrewarm();
  }
  /** Its sequence is taken first, so a warm request sent after it in the same task (prewarmNow) is never invalidated by
   *  it. A thread switched back to before the dwell keeps its spare. */
  function retireLeftSpare(): void {
    const id = warmedSession; if (!id || id === deps.sessionId()) return;
    warmedSession = undefined;
    void deps.call('cancel_prewarm', { sessionId: id, seq: nextPrewarmSeq() }).catch(() => undefined);
  }
  /** The reader typed in the prompt within KEYSTROKE_PRIORITY_MS (no layout read). */
  function typingRecently(at = performance.now()): boolean { return at - lastKeystrokeAt < KEYSTROKE_PRIORITY_MS; }
  function stopDwell(): void {
    if (!prewarmDwell) return;
    window.clearTimeout(prewarmDwell.timer);
    prewarmDwell.observer.disconnect();
    document.removeEventListener('visibilitychange', syncDwellVisibility);
    prewarmDwell = undefined;
  }
  function syncDwellVisibility(): void {
    const dwell = prewarmDwell;
    if (!dwell) return;
    if (!conversationVisible(dwell.pane)) {
      window.clearTimeout(dwell.timer);
      dwell.timer = undefined; dwell.openedAt = undefined;
      return;
    }
    if (dwell.openedAt !== undefined) return;
    const openedAt = dwell.openedAt = Date.now();
    const schedule = (): void => {
      dwell.timer = window.setTimeout(() => {
        dwell.timer = undefined;
        if (deps.sessionId() !== dwell.id) { stopDwell(); return; }
        if (!conversationVisible(dwell.pane)) { syncDwellVisibility(); return; }
        if (typingRecently()) { schedule(); return; }
        prewarmWhenIdle('dwell');
      }, Math.max(0, openedAt + dwellDelay(prewarmBrowse, openedAt) - Date.now(), KEYSTROKE_PRIORITY_MS - (performance.now() - lastKeystrokeAt)));
    };
    schedule();
  }
  /** Start a dwell only while the same conversation is shown, restarting if it was covered. */
  function prewarmAfterDwell(id: string): void {
    stopDwell();
    if (!prewarmEnabled()) return;
    const pane = document.querySelector<HTMLElement>('.conversation-pane');
    if (!pane) return;
    // A New task is asked for outright, not browsed past: it warms at the usual dwell.
    const opened = deps.sessions().find(task => task.id === id);
    if (deps.isPendingDraft(id) || opened?.draft) prewarmBrowse = afterTyping(prewarmBrowse);
    const observer = new MutationObserver(syncDwellVisibility);
    for (let node: HTMLElement | null = pane; node; node = node.parentElement) {
      observer.observe(node, { attributes: true, attributeFilter: ['class', 'hidden', 'inert', 'style'] });
    }
    observer.observe(document, { subtree: true, attributes: true, attributeFilter: ['open'] });
    document.addEventListener('visibilitychange', syncDwellVisibility);
    prewarmDwell = { id, pane, observer };
    syncDwellVisibility();
  }
  /** The shown prompt's thread, warmed when it is sendable: a command or a pending queued send never warms, and typing
   *  under way leaves an expired spare to the pause (the input listener) rather than spawning mid-burst. */
  function prewarmShownThread(trigger: PrewarmTrigger): void {
    const prompt = promptField(), text = prompt?.value ?? '';
    if (document.hidden || !prompt || prompt.disabled || prompt.dataset.sessionId !== deps.sessionId()) return;
    if (SPECULATIVE_REASONS.has(trigger) && !conversationShown()) return;
    if (text.trimStart().startsWith('/') || deps.queued(deps.sessionId())) return;
    const s = prewarmCandidate(); if (!s) return;
    const key = prewarmKey(s);
    if (prewarmDecision(trigger, key) === 'skip' || (prewarmedDraft?.key === key && performance.now() - lastKeystrokeAt < PREWARM_PAUSE_MS)) return;
    if (prewarmNow(s, text, false, trigger)) prewarmBrowse = afterRequest(prewarmBrowse, trigger, Date.now());
  }
  /** Warms the shown thread once the frame showing it is out and the main thread is idle (capped at PREWARM_IDLE_MS),
   *  so neither the thread's first paint nor a keystroke waits for the request. Repeated asks share one callback. */
  function prewarmWhenIdle(trigger: PrewarmTrigger): void {
    if (trigger === 'stream-end') warmAfterRunEnd(); else warmWhenIdle(trigger);
  }
  function warmWhenIdle(trigger: PrewarmTrigger): void {
    // A run ending or a click is a stronger reason than a dwell: the shared callback takes it.
    if (prewarmIdlePending) { if (trigger !== 'dwell') prewarmIdleTrigger = trigger; return; }
    if (document.hidden) return;
    prewarmIdlePending = true; prewarmIdleTrigger = trigger;
    const epoch = prewarmIdleEpoch;
    const fire = (): void => {
      if (epoch !== prewarmIdleEpoch) return;
      prewarmIdlePending = false;
      syncDwellVisibility();
      const dwellReady = prewarmDwell?.openedAt !== undefined && prewarmDwell.timer === undefined;
      if (prewarmIdleTrigger === 'dwell' && !dwellReady) return;
      retireLeftSpare(); prewarmShownThread(prewarmIdleTrigger);
      if (dwellReady) stopDwell();
    };
    requestAnimationFrame(() => {
      if (typeof window.requestIdleCallback === 'function') window.requestIdleCallback(fire, { timeout: PREWARM_IDLE_MS });
      else window.setTimeout(fire, 0);
    });
  }
  /** The run on the shown thread ended: it warms once the thread has stayed open PREWARM_STREAM_END_MS, never if the
   *  reader moved on (leavePrewarm clears the timer). Typing meanwhile asks for its own spare at once, as usual. */
  function warmAfterRunEnd(): void {
    const id = deps.sessionId();
    window.clearTimeout(prewarmRunEndTimer);
    prewarmEndedAt = Date.now();
    // A run the reader watched end is work in this thread, not browsing past it: the next thread warms at the usual dwell.
    prewarmBrowse = afterTyping(prewarmBrowse);
    prewarmRunEndTimer = window.setTimeout(() => {
      prewarmRunEndTimer = undefined;
      if (deps.sessionId() === id && conversationShown()) warmWhenIdle('stream-end');
    }, PREWARM_STREAM_END_MS);
  }
  /** Enter sends (or inserts a line): never a keystroke to give way to, so the reply's first token is never held behind it. */
  const noteKeystroke = (event: Event): void => {
    if ((event.target as Element | null)?.id !== 'prompt') return;
    if (event instanceof KeyboardEvent ? event.key === 'Enter' && !isImeKey(event) : (event as InputEvent).inputType === 'insertLineBreak') return;
    lastKeystrokeAt = performance.now();
  };
  for (const name of ['keydown', 'beforeinput']) document.addEventListener(name, noteKeystroke, { capture: true, passive: true });
  document.addEventListener('input', event => {
    const prompt = event.target as HTMLTextAreaElement | null;
    if (prompt?.id !== 'prompt') return;
    lastKeystrokeAt = performance.now();
    prewarmBrowse = afterTyping(prewarmBrowse);
    const text = prompt.value;
    if (/^\s*\//.test(text)) { cancelPrewarm(); return; }
    // An emptied prompt keeps its spare: the thread is as sendable as before.
    if (!text || prewarmTimer !== undefined) return;
    const s = prewarmCandidate(); if (!s) return;
    const armedId = s.id, armedKey = prewarmKey(s);
    if (prewarmDecision('typing', armedKey) === 'skip' || !text.trim()) return;
    // No spare asked for this thread as it is now (the idle warm was refused, or a model or mode changed): ask at once.
    if (prewarmedDraft?.key !== armedKey) { prewarmNow(s, text, false, 'typing'); return; }
    // An expired spare (or a live one due a touch) waits for a pause. One timer per pause: keystrokes only move
    // lastKeystrokeAt, and a timer that fires mid-burst waits out the rest.
    const waitForPause = (): void => {
      const quiet = performance.now() - lastKeystrokeAt;
      if (quiet < PREWARM_PAUSE_MS) { prewarmTimer = window.setTimeout(waitForPause, PREWARM_PAUSE_MS - quiet); return; }
      prewarmTimer = undefined;
      const current = deps.session(), value = promptField()?.value ?? '';
      if (current?.id !== armedId || prewarmKey(current) !== armedKey || !value.trim()) return;
      // A touch, a lapsed spare or a refusal due its retry: each repeats the key's request (prewarmNow's `touch`).
      if (prewarmDecision('typing', armedKey) !== 'skip') prewarmNow(current, value, true, 'typing');
    };
    prewarmTimer = window.setTimeout(waitForPause, PREWARM_PAUSE_MS);
  });
  // Send intent: the pointer on Send warms at once; a click into the prompt warms an idle thread whose spare lapsed.
  document.addEventListener('pointerover', event => {
    if (!(event.target as Element | null)?.closest?.('#composer .send-button:not(.stop-button)')) return;
    const text = promptField()?.value ?? '';
    if (!text.trimStart().startsWith('/')) prewarmNow(undefined, text);
  }, { passive: true });
  document.addEventListener('pointerdown', event => {
    if ((event.target as Element | null)?.id === 'prompt') prewarmWhenIdle('intent');
  }, { capture: true, passive: true });
  document.addEventListener('paste', event => {
    const prompt = event.target as HTMLTextAreaElement | null;
    if (prompt?.id !== 'prompt') return;
    const pasted = event.clipboardData?.getData('text/plain');
    const text = pasted ? prompt.value.slice(0, prompt.selectionStart) + pasted + prompt.value.slice(prompt.selectionEnd) : prompt.value;
    prewarmNow(undefined, text);
  });
  window.addEventListener(PREWARM_SETTING_EVENT, event => {
    if ((event as CustomEvent<boolean>).detail) {
      const id = deps.sessionId();
      if (id) prewarmAfterDwell(id);
      return;
    }
    // Turning warm-up off retires the live spare and cancels anything scheduled.
    stopDwell();
    window.clearTimeout(prewarmRunEndTimer); prewarmRunEndTimer = undefined;
    prewarmIdlePending = false; prewarmIdleEpoch++;
    const warmed = warmedSession ?? prewarmedDraft?.sessionId;
    warmedSession = undefined; resetPrewarm();
    if (warmed) void deps.call('cancel_prewarm', { sessionId: warmed, seq: nextPrewarmSeq() }).catch(() => undefined);
  });
  return {
    prewarmNow, resetPrewarm, cancelPrewarm, leavePrewarm, prewarmAfterDwell, prewarmWhenIdle,
    lastKeystrokeAt: () => lastKeystrokeAt,
    noteTyped: () => { lastKeystrokeAt = performance.now(); },
    forgetKeystrokes: () => { lastKeystrokeAt = -Infinity; },
  };
}
