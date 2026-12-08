/* Flat-look fade (src/motion.css "Flat-look fade"). While a stream is on screen (html[data-streaming]) or the sky
 * reports costly paint (html[data-costly-paint]) the glass goes flat. Streaming also flattens soft shadows. Transitions stay off
 * because an eased shadow or fill would repaint on every streamed frame. The swap itself would then snap, so for a moment
 * after either edge html carries data-flat-fade, under which those surfaces cross-fade box-shadow and background-color.
 * Nothing transitions in between, so the stream pays nothing per frame. The observer runs as a microtask after the
 * attribute flips, before the style recalc that applies it, so the fade's transition is in place for the change.
 * Hidden or unfocused windows swap instantly and cancel any pending fade. Restoring shadows also
 * skips the fade while a background run is still working. */
const STREAMING = 'data-streaming', COSTLY_PAINT = 'data-costly-paint';
const FADE_ATTRIBUTE = 'data-flat-fade';
/** The fade's span: --ds-ease-out (180 ms) plus a frame's slack. */
export const FLAT_FADE_MS = 200;

export function installFlatLookFade(root: HTMLElement = document.documentElement): () => void {
  const read = () => {
    const streaming = root.hasAttribute(STREAMING);
    return { streaming, flat: streaming || root.hasAttribute(COSTLY_PAINT) };
  };
  let was = read(), timer = 0;
  const cancel = (): void => { window.clearTimeout(timer); timer = 0; root.removeAttribute(FADE_ATTRIBUTE); };
  const visibility = (): void => { if (document.hidden || !document.hasFocus()) cancel(); };
  const observer = new MutationObserver(() => {
    const now = read();
    const streamChanged = now.streaming !== was.streaming;
    if (!streamChanged && now.flat === was.flat) return;
    was = now;
    cancel();
    if (document.hidden || !document.hasFocus()) return;
    if (!now.streaming && document.querySelector('#navigation .task-indicator.running')) return;
    root.setAttribute(FADE_ATTRIBUTE, (streamChanged ? now.streaming : now.flat) ? 'in' : 'out');
    timer = window.setTimeout(() => { timer = 0; root.removeAttribute(FADE_ATTRIBUTE); }, FLAT_FADE_MS);
  });
  observer.observe(root, { attributes: true, attributeFilter: [STREAMING, COSTLY_PAINT] });
  document.addEventListener('visibilitychange', visibility);
  window.addEventListener('blur', cancel);
  return () => {
    observer.disconnect(); cancel();
    document.removeEventListener('visibilitychange', visibility);
    window.removeEventListener('blur', cancel);
  };
}
