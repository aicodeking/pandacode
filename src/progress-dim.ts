import { fadeTo } from './progress-motion';

/* Keeps the expanded PiP card out of the way. It softens to READING while the user scrolls
 * the transcript (wheel, touch, scroll keys: never the app's own stick-to-bottom scrolling)
 * or types in the composer, coming back after IDLE ms; whenever it covers the transcript's text column it
 * softens to AWAY while the pointer is over the transcript. While soft, only the header takes the pointer
 * (`.is-dim`): clicks anywhere else on the card reach the transcript underneath, and
 * hovering the header wakes it. Hover, keyboard focus inside, the lightbox and a new iteration
 * (`wake()`) bring it back to full strength. */

const READING = 0.55, AWAY = 0.14, IDLE = 1200, NARROW = 1000;
const SCROLL_KEYS = new Set(['PageUp', 'PageDown', 'Home', 'End', 'ArrowUp', 'ArrowDown', ' ']);

export type DimHost = { card(): HTMLElement | null; busy(): boolean };
export type Dimmer = { apply(): void; wake(ms?: number): void };

export function createDimmer(root: HTMLElement, host: DimHost): Dimmer {
  let active = 0, activeAt = 0, away = false, hovered = false, wokenUntil = 0, wakeTimer = 0;
  // What the card was last given (`apply`): typing and pointer moves write only when the level or the card changes.
  let shownCard: HTMLElement | null = null, shownLevel = 1;
  const pane = () => root.parentElement;
  /** A card on screen to soften: nothing to do while the PiP is hidden or collapsed to its pill. */
  const card = (): HTMLElement | null => root.hidden ? null : host.card();
  /** The card sits over the transcript's text column (narrow panes, or wide ones with panels open). */
  function covers(shown: HTMLElement): boolean {
    const box = shown.getBoundingClientRect(), column = document.querySelector('#transcript > *')?.getBoundingClientRect();
    if (!column) return (pane()?.clientWidth ?? NARROW) < NARROW;
    return box.right > column.left && box.left < column.right;
  }
  function level(): number {
    // Keyboard focus holds it; focus left behind by a click does not.
    if (hovered || host.busy() || root.querySelector(':focus-visible') || Date.now() < wokenUntil) return 1;
    return active ? READING : away ? AWAY : 1;
  }
  /** Writes the card's level; `force` (the PiP's own calls, after a render) writes even when nothing seems to change. */
  function write(force: boolean): void {
    const shown = card();
    if (!shown) {
      if (shownCard || force) { root.classList.remove('is-dim', 'is-away'); shownCard = null; shownLevel = 1; }
      return;
    }
    const value = level();
    if (!force && shown === shownCard && value === shownLevel) return;
    shownCard = shown; shownLevel = value;
    root.classList.toggle('is-dim', value < 1);
    root.classList.toggle('is-away', value === AWAY);
    fadeTo(shown, value, value < 1 ? 420 : 240);
  }
  const apply = (): void => write(true);
  const update = (): void => write(false);
  /** Reading activity: one timer per quiet stretch, not one per key (it re-arms for the remainder when it fires early). */
  function activity(): void {
    if (!card()) return;
    activeAt = Date.now();
    if (!active) active = window.setTimeout(settle, IDLE);
    update();
  }
  function settle(): void {
    const left = activeAt + IDLE - Date.now();
    if (left > 0) { active = window.setTimeout(settle, left); return; }
    active = 0; update();
  }
  const on = (target: EventTarget | null, type: string, listener: EventListener) => target?.addEventListener(type, listener, { passive: true });
  const transcript = document.querySelector('#transcript');
  on(transcript, 'wheel', activity);
  on(transcript, 'touchmove', activity);
  on(transcript, 'keydown', event => { if (SCROLL_KEYS.has((event as KeyboardEvent).key)) activity(); });
  on(document, 'input', event => { if ((event.target as Element).closest?.('#composer-area')) activity(); });
  on(document, 'pointermove', event => {
    const target = event.target as Element;
    // The layout reads (`covers`) only while a card shows and the pointer is over the transcript.
    const shown = away || target.closest?.('#transcript') ? card() : null;
    const next = Boolean(shown) && Boolean(target.closest?.('#transcript')) && !root.contains(target) && covers(shown!);
    if (next !== away) { away = next; update(); }
  });
  on(root, 'pointerenter', () => { hovered = true; away = false; update(); });
  on(root, 'pointerleave', () => { hovered = false; update(); });
  on(root, 'focusin', update);
  on(root, 'focusout', () => queueMicrotask(update));
  return {
    apply,
    /** Full strength for a moment, as when a new iteration arrives. */
    wake(ms = 1800) {
      wokenUntil = Date.now() + ms;
      clearTimeout(wakeTimer); wakeTimer = window.setTimeout(update, ms + 20);
      apply();
    },
  };
}
