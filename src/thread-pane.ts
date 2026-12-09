import { shortcut } from './platform';

/** Closing the thread pane (`.workspace.thread-closed`, inset-shell.css): the inspector fills the main area beside the
 *  sidebar. The choice persists, but only takes effect while the inspector shows in the Conversation view, so a closed
 *  inspector never leaves an empty window: hiding the inspector (or any view that has none) brings the thread back. */
const KEY = 'pandacode.threadPane.closed';
let closed = (() => {
  try { return localStorage.getItem(KEY) === 'true'; } catch (cause) { console.warn('Could not read the thread pane choice', cause); return false; }
})();

export const THREAD_PANE_SHORTCUT = 'Meta+\\ Control+\\';
export const threadPaneTip = (label: string): string => `${label} (${shortcut('\\')})`;

export function chooseThreadPaneClosed(next: boolean): void {
  closed = next;
  try { localStorage.setItem(KEY, String(next)); } catch (cause) { console.warn('Could not save the thread pane choice', cause); }
}

/** Applies the choice to the shell. `hide` is the dock's Hide thread (inside the thread, so it goes with it); `show` is
 *  the inspector strip's Show thread, there only while the thread is closed. `inspectorVisible`: the column shows now. */
export function syncThreadPane(workspace: HTMLElement, hide: HTMLElement, show: HTMLElement, inspectorVisible: boolean): void {
  const hidden = closed && inspectorVisible;
  workspace.classList.toggle('thread-closed', hidden);
  for (const toggle of [hide, show]) toggle.setAttribute('aria-expanded', String(!hidden));
  show.hidden = !hidden;
}
