/* Flat-look fade (src/motion.css "Flat-look fade"). While a stream is on screen (html[data-streaming]) or the sky
 * reports costly paint (html[data-costly-paint]) the glass goes flat. Streaming also flattens soft shadows. Transitions stay off
 * because an eased shadow or fill would repaint on every streamed frame. The swap itself would then snap, so for a moment
 * after either edge html carries data-flat-fade, under which those surfaces cross-fade box-shadow and background-color.
 * Nothing transitions in between, so the stream pays nothing per frame. The observer runs as a microtask after the
 * attribute flips, before the style recalc that applies it, so the fade's transition is in place for the change.
 * Only a hidden document (no frames paint) swaps instantly and cancels a pending fade; an unfocused window or one with
 * background runs still fades, since page-state.ts holds data-streaming on so each edge comes at most once per settle.
 * Reduced motion turns the fade rules off in CSS. */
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
  const visibility = (): void => { if (document.hidden) cancel(); };
  const observer = new MutationObserver(() => {
    const now = read();
    const streamChanged = now.streaming !== was.streaming;
    const flatChanged = now.flat !== was.flat;
    if (!streamChanged && !flatChanged) return;
    was = now;
    // A stream edge inside a running 'in' fade keeps it and its timer: that fade already eases the shadows, and
    // restarting as 'shadow' would drop the blur while the fill is still see-through. ('out' means no stream and no
    // costly paint, so any stream edge after it changes the flat look and restarts below.)
    if (!flatChanged && timer && root.getAttribute(FADE_ATTRIBUTE) === 'in') return;
    cancel();
    if (document.hidden) return;
    // 'in'/'out' only when the glass itself goes flat or comes back. A stream edge under costly paint changes the
    // shadows alone: 'shadow' fades them while the blur stays dropped (motion.css holds it only through 'in').
    root.setAttribute(FADE_ATTRIBUTE, !flatChanged ? 'shadow' : now.flat ? 'in' : 'out');
    timer = window.setTimeout(() => { timer = 0; root.removeAttribute(FADE_ATTRIBUTE); }, FLAT_FADE_MS);
  });
  observer.observe(root, { attributes: true, attributeFilter: [STREAMING, COSTLY_PAINT] });
  document.addEventListener('visibilitychange', visibility);
  return () => {
    observer.disconnect(); cancel();
    document.removeEventListener('visibilitychange', visibility);
  };
}
