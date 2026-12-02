/** Settings → Appearance → Reduce animations (#571). The system Reduce Motion preference is
 *  honoured by the stylesheets on its own; this attribute adds the same stops by choice, for a
 *  slower machine or a calmer screen. Nothing but the choice is stored. */
const preferenceKey = 'pandacode.reduceMotion';
const attribute = 'data-reduce-motion';

export function restoreReducedMotion(): void {
  try {
    document.documentElement.toggleAttribute(attribute, localStorage.getItem(preferenceKey) === '1');
  } catch { /* The default appearance stays. */ }
}

export function reducedMotionEnabled(): boolean {
  return document.documentElement.hasAttribute(attribute);
}

export function setReducedMotionEnabled(enabled: boolean): void {
  document.documentElement.toggleAttribute(attribute, enabled);
  try {
    if (enabled) localStorage.setItem(preferenceKey, '1');
    else localStorage.removeItem(preferenceKey);
  } catch { /* Keep the choice for this launch. */ }
}
