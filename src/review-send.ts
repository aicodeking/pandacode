/* Line comments' Add to message button, its prompt (review-prompt.ts) and live region
 * (docs/line-comments.md). Its own chunk with its CSS (review-send.css), loaded with the Changes view,
 * a saved diff or the comment UI; the store is review-comments.ts. */
import './review-send.css';
import type { ReviewScope, ReviewStore } from './review-comments';
import { reviewPrompt } from './review-prompt';
import { icon } from './dom';

let announcer: HTMLElement | null = null;
/** Says what just happened in the Changes view (a comment added or deleted, comments added to the
 * message) through one polite live region. A saved diff's dialog says it with its status text instead. */
export function announce(text: string): void {
  if (!announcer) {
    announcer = Object.assign(document.createElement('div'), { className: 'sr-only rc-announcer' });
    announcer.setAttribute('role', 'status');
    announcer.setAttribute('aria-live', 'polite');
  }
  const region = announcer;
  if (region.parentElement !== document.body) document.body.append(region);
  // Emptied first, so the same words twice in a row are read twice.
  region.textContent = '';
  setTimeout(() => { region.textContent = text; }, 30);
}

const plural = (count: number, word: string): string => `${count} ${word}${count === 1 ? '' : 's'}`;
const NO_COMPOSER = 'There is no composer to add the comments to.';
const SPLIT_NAME = 'Comments are hidden in Split. Switch to Unified to add them.';

type SendOptions = {
  thread: string; scope: ReviewScope; glyph: string; where: string;
  /** A saved diff's dialog: its visible status text (also its live region) says what Add did. */
  status?: HTMLElement;
  /** Without `status`: a toast for no composer (what was added goes to the live region). */
  notify?(text: string): void;
};

/**
 * The button that adds `thread`'s comments in `scope` (the Changes view's live ones, or one saved
 * diff's, named `where`) to the message in the composer, without sending it: hidden while there are
 * none, "Add N to message" with a speech bubble, its full name in its label. Text is updated in
 * place: pressing it from a comment field saves that comment between mousedown and click.
 */
export function mountSendButton(button: HTMLButtonElement, store: ReviewStore, { thread, scope, glyph, where, status, notify }: SendOptions): { update(): void; stop(): void } {
  button.type = 'button';
  button.classList.add('rc-send');
  // " to message" goes in a narrow header (review-send.css); the full name is the label's.
  const label = document.createElement('span'), words = document.createTextNode(''), more = document.createElement('span');
  more.className = 'rc-send-more';
  more.textContent = ' to message';
  label.append(words, more);
  button.innerHTML = glyph;
  button.append(label);
  let shown = -1;
  const update = () => {
    const count = store.count(scope, thread);
    // A new count makes the last status stale.
    if (count !== shown && status) status.textContent = '';
    shown = count;
    button.hidden = !count;
    if (!count) return;
    const name = button.disabled ? SPLIT_NAME : `Add ${plural(count, 'comment')} on ${where} to the message (not sent; they're cleared here)`;
    if (words.data !== `Add ${count}`) words.data = `Add ${count}`;
    button.setAttribute('aria-label', name);
    button.title = name;
  };
  const say = (text: string, fallback?: (text: string) => void) => { if (status) status.textContent = text; else fallback?.(text); };
  const click = () => {
    const sent = store.send(scope, thread, reviewPrompt);
    if (!sent) { if (store.count(scope, thread)) say(NO_COMPOSER, notify); return; }
    say(`Added ${plural(sent, 'comment')} to the message`, announce);
    // A saved diff's dialog stays open over the composer: focus (on the button, now hidden, or
    // already lost) moves to the diff.
    const dialog = button.closest('dialog');
    if (dialog && (document.activeElement === button || !dialog.contains(document.activeElement))) dialog.querySelector<HTMLElement>('.diff-viewer-content')?.focus();
  };
  button.addEventListener('click', click);
  const unsubscribe = store.subscribe(update);
  update();
  return { update, stop: unsubscribe };
}

/** A saved diff's Add to message, with its status text beside it, at the end of the dialog's summary row. */
export function mountSavedDiffSend(summary: Element, store: ReviewStore, thread: string, scope: ReviewScope): { stop(): void } {
  const button = Object.assign(document.createElement('button'), { className: 'ds-btn' });
  const status = Object.assign(document.createElement('span'), { className: 'rc-send-status' });
  status.setAttribute('role', 'status');
  summary.append(button, status);
  const send = mountSendButton(button, store, { thread, scope, glyph: icon('chat'), where: "this turn's diff", status });
  // Comments are hidden in Split (diff-viewer.ts says so): Add stays in place, disabled, saying why.
  const host = summary.parentElement!;
  const layout = () => {
    const split = Boolean(host.querySelector('.diff-viewer[data-diff-layout="split"]'));
    if (button.disabled !== split) { button.disabled = split; send.update(); }
  };
  const observer = new MutationObserver(layout);
  observer.observe(host, { subtree: true, childList: true, attributes: true, attributeFilter: ['data-diff-layout'] });
  layout();
  return { stop() { observer.disconnect(); send.stop(); } };
}
