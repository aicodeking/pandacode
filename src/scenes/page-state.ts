/** Page-wide load signals the CSS reads (src/motion.css), written on `<html>` only when they change:
 *
 * - `data-window-inactive` while the document is hidden. A visible window keeps animating its pulses and spinners.
 * - `data-streaming` while a visible thread or /btw panel streams, the background crowd reaches CROWD_STREAMS,
 *   or a hidden document has an active run.
 *   Streaming surfaces use solid glass fills and flat shadows so changing text behind glass can repaint without
 *   recomputing its blur. Settings covers visible streams; the live count still applies.
 *   It turns on at once but off only after the condition has held false for STREAMING_OFF_HOLD_MS, so team runs
 *   crossing CROWD_STREAMS or back-to-back turns never flap the look; a condition that comes back cancels the turn-off.
 *
 * MutationObservers track the stream markers, view and panel changes without polling. */
import { CROWD_STREAMS } from '../sky-still';

const VISIBLE_STREAM = [
  '.main-pane:not(.terminal-maximized) .conversation-pane:not([hidden]) #transcript[data-running]',
  '.main-pane:not(.terminal-maximized) .work-area>.thread-tile[data-running]:not([hidden])',
  '#inspector:not([hidden]) #inspector-content:not([hidden]) > .btw-panel:not([hidden]) .btw-toolbar [data-action="stop"]',
].join(', ');
const ANY_STREAM = '#transcript[data-running], .work-area>.thread-tile[data-running], .btw-toolbar [data-action="stop"]';
/** Views in which the conversation pane is not on screen. */
const PANE_HIDDEN = '.settings-open';
const INACTIVE = 'data-window-inactive', STREAMING = 'data-streaming';
/** How long the streaming condition must stay false before the flat look lifts. */
export const STREAMING_OFF_HOLD_MS = 1500;

let installed: (() => void) | null = null;
let streamCount = 0;
let streamCountChanged: (() => void) | undefined;

/** Publishes the number of live streams, including ones whose threads are hidden. */
export function setPageStreamCount(total: number): void {
  if (total === streamCount) return;
  streamCount = total;
  streamCountChanged?.();
}

/** Starts the signals once per page (the main sky calls it); returns the stop function. */
export function watchPageState(): () => void {
  if (installed) return installed;
  const root = document.documentElement;
  const set = (name: string, on: boolean): void => { if (root.hasAttribute(name) !== on) root.toggleAttribute(name, on); };

  // Only a hidden document pauses the indicators: a window that is visible but blurred still shows its working spinners.
  const syncInactive = (): void => set(INACTIVE, document.hidden);

  const workspace = document.querySelector<HTMLElement>('.workspace');
  const streaming = (): boolean => {
    if (streamCount >= CROWD_STREAMS || (document.hidden && (streamCount > 0 || document.querySelector(ANY_STREAM)))) return true;
    if (workspace?.matches(PANE_HIDDEN)) return false;
    return document.querySelector(VISIBLE_STREAM) !== null;
  };
  let offTimer = 0;
  const syncStreaming = (): void => {
    if (streaming()) {
      window.clearTimeout(offTimer); offTimer = 0;
      set(STREAMING, true);
      return;
    }
    if (offTimer || !root.hasAttribute(STREAMING)) return;
    offTimer = window.setTimeout(() => { offTimer = 0; if (!streaming()) set(STREAMING, false); }, STREAMING_OFF_HOLD_MS);
  };
  const syncVisibility = (): void => { syncInactive(); syncStreaming(); };
  let queued = false;
  const schedule = (): void => {
    // One read per task however many records a render makes.
    if (queued) return;
    queued = true;
    queueMicrotask(() => { queued = false; syncStreaming(); });
  };
  // Observe mounts only on their direct parents. Streamed rows and text never wake these observers.
  const observer = new MutationObserver(schedule);
  const inspector = document.getElementById('inspector'), content = document.getElementById('inspector-content');
  const sideControls = new MutationObserver(schedule);
  const watchSidePanel = (): void => {
    sideControls.disconnect();
    const panel = content?.querySelector(':scope > .btw-panel'), toolbar = panel?.querySelector('.btw-toolbar');
    if (panel) sideControls.observe(panel, { attributes: true, attributeFilter: ['hidden'] });
    // The composer swaps Stop for Send when the side run ends, even if the final live text is still mounted.
    if (toolbar) sideControls.observe(toolbar, { childList: true });
  };
  const mounts = new MutationObserver(records => {
    if (records.some(record => record.target === content)) watchSidePanel();
    schedule();
  });
  const area = document.querySelector('.work-area');
  if (area) {
    observer.observe(area, { subtree: true, attributes: true, attributeFilter: ['data-running', 'hidden'] });
    mounts.observe(area, { childList: true });
  }
  if (inspector) observer.observe(inspector, { attributes: true, attributeFilter: ['hidden'] });
  if (content) {
    observer.observe(content, { attributes: true, attributeFilter: ['hidden'] });
    mounts.observe(content, { childList: true });
    watchSidePanel();
  }
  const transcript = document.getElementById('transcript');
  if (transcript && !area?.contains(transcript)) observer.observe(transcript, { attributes: true, attributeFilter: ['data-running'] });
  const pane = transcript?.closest('.conversation-pane');
  if (pane && !area?.contains(pane)) observer.observe(pane, { attributes: true, attributeFilter: ['hidden'] });
  if (workspace) observer.observe(workspace, { attributes: true, attributeFilter: ['class'] });
  const mainPane = document.querySelector('.main-pane');
  if (mainPane) observer.observe(mainPane, { attributes: true, attributeFilter: ['class'] });

  streamCountChanged = schedule;
  document.addEventListener('visibilitychange', syncVisibility);
  syncVisibility();

  installed = () => {
    observer.disconnect(); mounts.disconnect(); sideControls.disconnect();
    window.clearTimeout(offTimer);
    streamCountChanged = undefined;
    document.removeEventListener('visibilitychange', syncVisibility);
    root.removeAttribute(INACTIVE); root.removeAttribute(STREAMING);
    installed = null;
  };
  return installed;
}

/** The glass is solid because agents stream (not because paints are costly): frames then say nothing about its cost. */
export const streamingGlass = (): boolean => document.documentElement.hasAttribute(STREAMING);
