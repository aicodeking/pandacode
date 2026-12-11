/* Pre-warm policy: when main.ts asks the native side for a spare Claude CLI (prewarm_claude). Pure: main.ts passes the
 * clock and what it has sent, and gets back whether to send nothing, a request that may start a new spare ('spawn'),
 * or a repeat for a spare already asked for under the same key ('touch': the native side extends its life instead of
 * starting another, and caps how many it starts a minute).
 *
 * - dwell: the thread opened has stayed open. The first thread a reader lands on warms after PREWARM_DWELL_MS, so the
 *   first word is fast; for PREWARM_BROWSE_WINDOW_MS after that warm, a further thread opened without a keystroke (or a
 *   New task) in between warms only after PREWARM_SETTLED_DWELL_MS, so flicking through threads starts a spare or two.
 * - typing: a draft being written. A spare asked for under this key is touched at a typing pause once
 *   PREWARM_TOUCH_MS have passed since the last request, so it never lapses mid-message and one key gets one spare.
 *   A key never asked for (or whose spare lapsed) asks for a new one. An empty draft asks nothing. A refused request
 *   (no CLI, or the native spawn cap) is asked again at a typing pause once PREWARM_REFUSED_RETRY_MS have passed, so a
 *   refusal never leaves a message being written without a spare for long.
 * - stream-end (a run ended): a new spare unless one for this key is alive, once the thread has stayed open
 *   PREWARM_STREAM_END_MS after the end with nothing typed (a keystroke warms at once anyway). A reader still on the
 *   reply that long is likely to answer it; one who moves on (a New task, the next thread) leaves before it, so no spare
 *   is started that nobody can use (run-end spares killed seconds later would fill the native churn cap). A run's end also ends
 *   browsing (afterTyping), as a keystroke does.
 * - intent (a click into the prompt): a new spare unless one for this key is alive. */

export type PrewarmTrigger = 'dwell' | 'typing' | 'stream-end' | 'intent';
export type PrewarmDecision = 'spawn' | 'touch' | 'skip';
/** Native IPC result: spare lifetime in ms, zero for unavailable, or null for a power-policy refusal. */
export type PrewarmResult = number | null;

export const PREWARM_DWELL_MS = 1_000;
export const PREWARM_SETTLED_DWELL_MS = 5_000;
export const PREWARM_BROWSE_WINDOW_MS = 10_000;
export const PREWARM_TOUCH_MS = 7_500;
export const PREWARM_STREAM_END_MS = 10_000;
export const PREWARM_REFUSED_RETRY_MS = 5_000;

/** Dwell warms so far: when the last went out, and whether the reader typed in a prompt since. */
export interface PrewarmBrowse {
  readonly lastDwellAt?: number;
  readonly typedSinceDwell: boolean;
}

export interface PrewarmInput {
  readonly trigger: PrewarmTrigger;
  /** The prompt holds text that is not a command. */
  readonly draft: boolean;
  readonly now: number;
  /** When a request under this exact key last went out (undefined: never, or forgotten by a send or settings change). */
  readonly keyRequestedAt?: number;
  /** When that key's spare lapses, per the native answer (undefined: no answer yet, so counted alive). */
  readonly keyAliveUntil?: number;
  /** The spare was unavailable (no CLI, spawn cap). A power-policy refusal leaves no request to back off. */
  readonly keyRefused?: boolean;
  /** dwell: when the thread was opened. */
  readonly openedAt?: number;
  /** stream-end: when the run ended. */
  readonly endedAt?: number;
  readonly browse: PrewarmBrowse;
}

export const NO_BROWSE: PrewarmBrowse = { typedSinceDwell: false };

/** How long a thread opened at `openedAt` must stay open before its dwell warm. */
export function dwellDelay(browse: PrewarmBrowse, openedAt: number): number {
  const browsing = browse.lastDwellAt !== undefined && !browse.typedSinceDwell && openedAt - browse.lastDwellAt < PREWARM_BROWSE_WINDOW_MS;
  return browsing ? PREWARM_SETTLED_DWELL_MS : PREWARM_DWELL_MS;
}

const keyAlive = (input: PrewarmInput): boolean =>
  input.keyRequestedAt !== undefined && (input.keyAliveUntil === undefined || input.keyAliveUntil > input.now);

export function decidePrewarm(input: PrewarmInput): PrewarmDecision {
  const alive = keyAlive(input);
  switch (input.trigger) {
    case 'typing':
      if (!input.draft) return 'skip';
      if (!alive) return 'spawn';
      if (input.keyRefused) return input.now - input.keyRequestedAt! >= PREWARM_REFUSED_RETRY_MS ? 'spawn' : 'skip';
      return input.now - input.keyRequestedAt! >= PREWARM_TOUCH_MS ? 'touch' : 'skip';
    case 'dwell': {
      if (alive) return 'skip';
      const openedAt = input.openedAt ?? input.now;
      return input.now - openedAt >= dwellDelay(input.browse, openedAt) ? 'spawn' : 'skip';
    }
    case 'stream-end':
      if (alive) return 'skip';
      return input.now - (input.endedAt ?? input.now) >= PREWARM_STREAM_END_MS ? 'spawn' : 'skip';
    case 'intent':
      return alive ? 'skip' : 'spawn';
  }
}

/** The browse record after a request went out for `trigger`. */
export function afterRequest(browse: PrewarmBrowse, trigger: PrewarmTrigger, now: number): PrewarmBrowse {
  return trigger === 'dwell' ? { lastDwellAt: now, typedSinceDwell: false } : browse;
}

/** The browse record after a keystroke in a prompt, or a thread the reader asked for outright (a New task): either
 *  ends browsing, so the next dwell is the usual one. */
export function afterTyping(browse: PrewarmBrowse): PrewarmBrowse {
  return browse.typedSinceDwell || browse.lastDwellAt === undefined ? browse : { ...browse, typedSinceDwell: true };
}
