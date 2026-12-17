import { t } from './i18n.ts';
import './ui-size.css';
import { nativeDesktop } from './bridge';
import { isImeKey } from './dom';
import { commandKey } from './platform';

/* Interface size. In the app it zooms the whole webview, like Safari's ⌘+, so icons, spacing and
 * layout grow with the text. A page cannot set the browser's zoom, so in the preview ⌘+ goes to the
 * browser, which does the same; the Settings buttons (and specs, which have no real browser zoom)
 * scale only the root font. */

const preferenceKey = 'pandacode.uiScale';
const minimum = .8, maximum = 1.6, step = .1;
let scale = 1;
try {
  const saved = Number(localStorage.getItem(preferenceKey));
  if (Number.isFinite(saved) && saved >= minimum && saved <= maximum) scale = Math.round(saved * 10) / 10;
} catch { /* Sizing remains available without storage. */ }
apply();

function apply(): void {
  document.documentElement.style.setProperty('--ui-scale', String(nativeDesktop ? 1 : scale));
  // The title-bar row keeps its on-screen height so it stays level with the native window buttons.
  document.documentElement.style.setProperty('--page-zoom', String(pageZoom()));
  if (!nativeDesktop) return;
  void import('@tauri-apps/api/webview')
    .then(({ getCurrentWebview }) => getCurrentWebview().setZoom(scale))
    .catch(cause => console.error('Setting the interface size failed', cause));
}

export function uiScale(): number { return scale; }
/** CSS pixels → window points: native views placed over the page multiply by this. */
export function pageZoom(): number { return nativeDesktop ? scale : 1; }
/** How much the root font is scaled on top of the page zoom (only in the browser preview). */
export function textScale(): number { return nativeDesktop ? 1 : scale; }

export function setUiScale(value: number): void {
  if (!Number.isFinite(value)) return;
  const next = Math.min(maximum, Math.max(minimum, Math.round(value * 10) / 10));
  if (next === scale) return;
  scale = next;
  apply();
  try { localStorage.setItem(preferenceKey, String(scale)); } catch { /* Keep the size for this session. */ }
  document.querySelectorAll<HTMLOutputElement>('[data-ui-size-value]').forEach(output => { output.value = `${Math.round(scale * 100)}%`; });
  document.querySelectorAll<HTMLButtonElement>('[data-action="ui-size-decrease"]').forEach(button => { button.disabled = scale === minimum; });
  document.querySelectorAll<HTMLButtonElement>('[data-action="ui-size-increase"]').forEach(button => { button.disabled = scale === maximum; });
  window.dispatchEvent(new Event('pandacode-ui-scale-change'));
  // Existing floating menus and browser bounds respond without remounting their DOM.
  window.dispatchEvent(new Event('resize'));
}

export function changeUiScale(direction: -1 | 1): void { setUiScale(scale + direction * step); }

export function uiSizeControls(): string {
  const modifier = commandKey;
  return `<div class="setting-row text-size-setting"><div><strong>${t('Interface size')}</strong><small>${t`${modifier} + / − to resize · ${modifier} 0 to reset`}</small></div><div class="text-size-controls" role="group" aria-label="${t('Interface size')}"><button type="button" data-action="ui-size-decrease" aria-label="${t('Decrease interface size')}" title="${t`Decrease interface size (${modifier} −)`}" ${scale === minimum ? 'disabled' : ''}>A−</button><output data-ui-size-value aria-label="${t('Current interface size')}" aria-live="polite">${Math.round(scale * 100)}%</output><button type="button" data-action="ui-size-increase" aria-label="${t('Increase interface size')}" title="${t`Increase interface size (${modifier} +)`}" ${scale === maximum ? 'disabled' : ''}>A+</button><button type="button" class="text-size-reset" data-action="ui-size-reset" aria-label="${t('Reset interface size')}" title="${t`Reset interface size (${modifier} 0)`}">${t('Reset')}</button></div></div>`;
}

export function zoomShortcutDirection(event: KeyboardEvent): -1 | 0 | 1 | undefined {
  if (!(event.metaKey || event.ctrlKey) || event.altKey || isImeKey(event) || event.defaultPrevented) return;
  switch (event.key) {
    case '+': case '=': return 1;
    case '-': return -1;
    case '0': return 0;
  }
}

/** Both capture handlers agree on who owns zoom, including when the pointer is over the stage but focus is outside it. */
export function canvasZoomOwner(target: EventTarget | null): Element | null {
  if (!(target instanceof Element) || target.closest('input,textarea,select,[contenteditable]')
    || document.querySelector('dialog[open], .floating-menu, .workspace.settings-open')) return null;
  const root = target.closest('.design-panel') ?? document.querySelector('.design-viewport:hover')?.closest('.design-panel');
  return root && !root.closest('[hidden], [inert]') && !root.matches('[data-staging], [data-switching]') && root.getClientRects().length ? root : null;
}

export function initializeUiSizing(): () => void {
  const onKeyDown = (event: KeyboardEvent) => {
    const direction = zoomShortcutDirection(event);
    if (direction === undefined || canvasZoomOwner(event.target)) return;
    if (!nativeDesktop && !navigator.webdriver) return;
    event.preventDefault();
    // Capture before terminal/menu handlers so the shortcut never becomes agent input.
    event.stopPropagation();
    if (direction) changeUiScale(direction);
    else setUiScale(1);
  };
  document.addEventListener('keydown', onKeyDown, true);
  return () => document.removeEventListener('keydown', onKeyDown, true);
}
