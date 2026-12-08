/* Motion for the visual-progress PiP. The surface animates through the Web Animations API
 * and settles immediately under reduced motion. */
import { releaseOnEnd } from './motion';
import { animateMotion, prefersReducedMotion } from './reduced-motion';

export const EASE = 'cubic-bezier(.22,1,.36,1)';
export const still = prefersReducedMotion;

export function play(el: Element, frames: Keyframe[], duration: number, options: { delay?: number; fill?: FillMode; easing?: string } = {}): Animation | undefined {
  if (still() || typeof el.animate !== 'function') return undefined;
  const fill = options.fill ?? 'backwards';
  // PiP swaps remove outgoing layers via animation.finished.
  const animation = animateMotion(el, frames, { duration, delay: options.delay ?? 0, easing: options.easing ?? EASE, fill }, true);
  // A filling-forwards animation stays with its caller, which may replay, cancel or read it after it ends (the play ring,
  // the PiP morph); every other one is released when it ends (WebKit otherwise keeps it and its element alive).
  return fill === 'forwards' || fill === 'both' ? animation : releaseOnEnd(animation);
}

/** Freeze an element where its animations have it now, then drop them. */
export function settle(el: Element): void {
  for (const animation of el.getAnimations()) {
    try { animation.commitStyles(); } catch { /* not rendered: nothing to keep */ }
    animation.cancel();
  }
}

const fades = new WeakMap<Element, Animation>(), heights = new WeakMap<Element, Animation>();
/** Drops the element's record of `animation` once it ends, so nothing holds a finished animation. */
function forgetOnEnd(map: WeakMap<Element, Animation>, el: Element, animation: Animation): void {
  const forget = (): void => { if (map.get(el) === animation) map.delete(el); };
  animation.addEventListener('finish', forget, { once: true });
  animation.addEventListener('cancel', forget, { once: true });
}

/** Fade to `to` from wherever the opacity is now. */
export function fadeTo(el: HTMLElement, to: number, duration = 320): void {
  const from = Number(getComputedStyle(el).opacity);
  fades.get(el)?.cancel();
  el.style.opacity = to === 1 ? '' : String(to);
  if (Math.abs(from - to) < 0.01) return;
  const animation = play(el, [{ opacity: from }, { opacity: to }], duration);
  if (animation) { fades.set(el, animation); forgetOnEnd(fades, el, animation); }
}

/** Glide the element's height from `from` px to its current height. */
export function flipHeight(el: HTMLElement, from: number): void {
  heights.get(el)?.cancel();
  const to = el.offsetHeight;
  if (Math.abs(to - from) < 2) return;
  const animation = play(el, [{ height: `${from}px` }, { height: `${to}px` }], 300);
  if (animation) { heights.set(el, animation); forgetOnEnd(heights, el, animation); }
}
