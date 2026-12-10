/* What the AppKit composer (native-composer.ts) reads from the page: the prompt's look (colours resolved to opaque
 * sRGB, type metrics, padding), whether it can be drawn over, its text, and the next focus stop for a Tab handed back. */
import type { Snapshot } from './native-composer-merge.ts';

export type Rgba = [number, number, number, number];
export type Style = {
  bg: Rgba; fg: Rgba; muted: Rgba; caret: Rgba;
  fontSize: number; lineHeight: number;
  padTop: number; padRight: number; padBottom: number; padLeft: number;
  light: boolean;
};

/** What else can own the keyboard or hide the prompt. */
export type Gate = { ownedElsewhere(): boolean; dictating(): boolean };

const clamp = (value: number): number => Math.max(0, Math.min(1, value));

/** WebKit serializes colors from color-mix() as color(srgb …). AppKit expects normalized channels. */
export function parseCssColor(color: string): Rgba | undefined {
  color = color.trim().toLowerCase();
  if (color === 'transparent') return [0, 0, 0, 0];
  const hex = /^#([\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})$/.exec(color)?.[1];
  if (hex) {
    const pairs = hex.length < 5 ? Array.from(hex, char => char + char) : hex.match(/../g)!;
    const [r, g, b, a = 1] = pairs.map(pair => parseInt(pair, 16) / 255);
    return [r, g, b, a];
  }
  const match = /^(rgba?\(|color\(srgb\s+)([^)]+)\)$/.exec(color);
  if (!match) return;
  const parts = match[2].split(/[\s,/]+/).filter(Boolean);
  if (parts.length < 3 || parts.length > 4) return;
  const divisor = match[1].startsWith('rgb') ? 255 : 1;
  const [r, g, b, a = 1] = parts.map((part, index) => clamp(parseFloat(part) / (part.endsWith('%') ? 100 : index === 3 ? 1 : divisor)));
  if ([r, g, b, a].every(Number.isFinite)) return [r, g, b, a];
}

/** The first layer is nearest the editor. Stop at an opaque surface before visiting farther ancestors. */
export function opaqueBackground(layers: Iterable<Rgba>, fallback: Rgba): Rgba {
  let red = 0, green = 0, blue = 0, remaining = 1;
  for (const [r, g, b, alpha] of layers) {
    const coverage = remaining * alpha;
    red += r * coverage; green += g * coverage; blue += b * coverage;
    remaining *= 1 - alpha;
    if (!remaining) break;
  }
  return [red + fallback[0] * remaining, green + fallback[1] * remaining, blue + fallback[2] * remaining, 1];
}

function* backgroundLayers(element: Element): Generator<Rgba> {
  for (let ancestor: Element | null = element; ancestor; ancestor = ancestor.parentElement) {
    const color = parseCssColor(getComputedStyle(ancestor).backgroundColor);
    if (color) yield color;
  }
}

/** IPC uses byte-valued RGB channels and normalized alpha. Keep blending in normalized sRGB. */
const nativeColor = ([r, g, b, a]: Rgba): Rgba => [r * 255, g * 255, b * 255, a];

export function sampleStyle(prompt: HTMLTextAreaElement): Style {
  // CSS masks the live WebKit text while AppKit owns it. Read the original inks in the same task.
  const masked = prompt.dataset.nativeInput;
  if (masked) delete prompt.dataset.nativeInput;
  try {
    const css = getComputedStyle(prompt), light = document.documentElement.dataset.theme !== 'dark';
    const fg = parseCssColor(css.color) ?? (light ? [0, 0, 0, 1] : [1, 1, 1, 1]);
    const muted = parseCssColor(getComputedStyle(prompt, '::placeholder').color) ?? parseCssColor(css.getPropertyValue('--muted')) ?? fg;
    const surface = prompt.closest('.composer-input, .composer-box, .composer') ?? prompt;
    const fallback = parseCssColor(css.getPropertyValue('--bg')) ?? (light ? [1, 1, 1, 1] : [0, 0, 0, 1]);
    const bg = opaqueBackground(backgroundLayers(surface), fallback);
    const fontSize = parseFloat(css.fontSize);
    return { bg: nativeColor(bg), fg: nativeColor(fg), muted: nativeColor(muted), caret: nativeColor(parseCssColor(css.caretColor) ?? fg),
      fontSize, lineHeight: parseFloat(css.lineHeight) || fontSize,
      padTop: parseFloat(css.paddingTop), padRight: parseFloat(css.paddingRight), padBottom: parseFloat(css.paddingBottom), padLeft: parseFloat(css.paddingLeft), light };
  } finally {
    if (masked) prompt.dataset.nativeInput = masked;
  }
}

/** Mid flat-look fade (flat-look-fade.ts) the fills are easing, so a sample catches an old or in-between colour. Keep
 * the last colours until the fade ends: the caller resamples when `data-flat-fade` goes, once, at the final fill. */
export function settledStyle(reducedMotion: MediaQueryList): (prompt: HTMLTextAreaElement) => Style {
  let last: Style | undefined;
  return prompt => {
    if (!last || document.documentElement.dataset.flatFade === undefined || reducedMotion.matches) last = sampleStyle(prompt);
    return last;
  };
}

export const popupOpen = (prompt: HTMLTextAreaElement): boolean => prompt.getAttribute('aria-expanded') === 'true';

export function activationRect(prompt: HTMLTextAreaElement, host: Gate, forcedColors: MediaQueryList): DOMRect | undefined {
  if (!prompt.isConnected || prompt.disabled || prompt.readOnly || document.hidden || prompt.dataset.caretPark
    || forcedColors.matches || host.dictating() || host.ownedElsewhere() || prompt.closest('[hidden], [inert]')) return;
  const rect = prompt.getBoundingClientRect();
  if (!(rect.width >= 20 && rect.height >= 16)) return;
  const css = getComputedStyle(prompt);
  if (css.visibility === 'visible' && css.opacity !== '0') return rect;
}

export function webSnapshot(prompt: HTMLTextAreaElement, rev: number): Snapshot {
  return { text: prompt.value, selectionStart: prompt.selectionStart, selectionEnd: prompt.selectionEnd, rev };
}

export function moveFocus(prompt: HTMLTextAreaElement, backwards: boolean): void {
  const from = document.activeElement;
  const stops = [...document.querySelectorAll<HTMLElement>(
    'a[href], area[href], button, input, select, textarea, iframe, summary, [contenteditable], [tabindex]',
  )].filter(element => element === prompt || (
    element.tabIndex >= 0 && !element.matches(':disabled, [disabled]') && !element.closest('[hidden], [inert]')
    && element.getClientRects().length > 0 && getComputedStyle(element).visibility === 'visible'
  ));
  const index = stops.findIndex(element => element === from);
  if (index < 0) return;
  const next = stops[(index + (backwards ? -1 : 1) + stops.length) % stops.length];
  if (next !== from) next.focus({ focusVisible: true } as FocusOptions);
}
