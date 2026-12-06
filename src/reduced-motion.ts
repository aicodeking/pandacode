/** Settings → Appearance → Reduce animations (#571). The system Reduce Motion preference is
 *  honoured by the stylesheets on its own; this attribute adds the same stops by choice, for a
 *  slower machine or a calmer screen. Nothing but the choice is stored. */
const preferenceKey = 'pandacode.reduceMotion';
const attribute = 'data-reduce-motion';
const systemPreference = '(prefers-reduced-motion: reduce)';
const preferenceChange = 'pandacode:reduced-motion-change';

export function restoreReducedMotion(): void {
  try {
    document.documentElement.toggleAttribute(attribute, localStorage.getItem(preferenceKey) === '1');
  } catch { /* The default appearance stays. */ }
}

export function reducedMotionEnabled(): boolean {
  return typeof document !== 'undefined' && document.documentElement.hasAttribute(attribute);
}

export function prefersReducedMotion(): boolean {
  return reducedMotionEnabled() || (typeof matchMedia === 'function' && matchMedia(systemPreference).matches);
}

export function onReducedMotionChange(change: () => void): void {
  window.addEventListener(preferenceChange, change);
  window.matchMedia(systemPreference).addEventListener('change', change);
}

export function setReducedMotionEnabled(enabled: boolean): void {
  const changed = enabled !== reducedMotionEnabled();
  document.documentElement.toggleAttribute(attribute, enabled);
  if (changed) window.dispatchEvent(new Event(preferenceChange));
  try {
    if (enabled) localStorage.setItem(preferenceKey, '1');
    else localStorage.removeItem(preferenceKey);
  } catch { /* Keep the choice for this launch. */ }
}

const active = new Map<Animation, boolean>();
let watching = false;

/** Track app motion so a preference change also settles animations already on screen. */
export function animateMotion(element: Element, frames: Keyframe[], timing: KeyframeAnimationOptions, finishOnReduce = false): Animation {
  if (!watching) {
    watching = true;
    onReducedMotionChange(() => {
      if (!prefersReducedMotion()) return;
      for (const [animation, finish] of active) {
        if (finish) animation.finish(); else animation.cancel();
      }
    });
  }
  const animation = element.animate(frames, timing);
  active.set(animation, finishOnReduce);
  const forget = () => { active.delete(animation); };
  animation.addEventListener('finish', forget, { once: true });
  animation.addEventListener('cancel', forget, { once: true });
  return animation;
}
