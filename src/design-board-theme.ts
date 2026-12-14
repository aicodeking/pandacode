/* A board's preview theme, read statically from its HTML or from a loaded frame: a small CSS colour parser (named,
 * hex, rgb/hsl/hwb/lab/lch/oklab/oklch), a matcher for the `html`/`body`/`:root` selectors that paint the page, the
 * cascade of their backgrounds and `color-scheme`, and the `prefers-color-scheme` rewrite a preview applies. Shared by
 * thread board cards (design-board-embed.ts), Connect and Studio. DOM-free at the top level, so Node tests import it. */

import type { BoardTheme, DesignTokens } from './design-studio-types.ts';
import { artboardHeight, artboardWidth, decodeHtmlEntities, resolveCssColor, safeDefaultView, safeDocumentBody, safeDocumentElement, safeElementChildren, safeElementHasAttribute, safeElementMetric, safeNodeTextContent, safeQuerySelector, safeQuerySelectorAll, setSafeNodeTextContent, tokenKey } from './design-tokens.ts';

/** A board's own source is read at most this far for its theme: a theme or page background sits in the head. */
const THEME_SCAN_MAX = 128 * 1024;
/** Choose the text palette with higher WCAG contrast on the board's surface. */
export function backgroundTheme(luminance: number, colors?: DesignTokens['colors'], extra?: DesignTokens['extra']): BoardTheme {
  const ink = (tone: BoardTheme, fallback: string): number => {
    const variables = new Map<string, Cascaded<string>>();
    for (const [key, value] of Object.entries(extra ?? {})) {
      if (!key.startsWith('dark.')) variables.set(`--${key}`, { priority: 0, value });
    }
    for (const [key, value] of Object.entries(colors?.light ?? {})) variables.set(`--color-${tokenKey(key)}`, { priority: 0, value });
    if (tone === 'dark') {
      for (const [key, value] of Object.entries(colors?.dark ?? {})) variables.set(`--color-${tokenKey(key)}`, { priority: 0, value });
      for (const [key, value] of Object.entries(extra ?? {})) {
        if (key.startsWith('dark.')) variables.set(`--${key.slice(5)}`, { priority: 0, value });
      }
    }
    return colorLuminance(colors?.[tone].text === undefined ? '' : rootVariables({ variables })('--color-text') ?? '') ?? colorLuminance(fallback)!;
  };
  const ratio = (ink: number) => (Math.max(luminance, ink) + .05) / (Math.min(luminance, ink) + .05);
  return ratio(ink('dark', '#f9fafb')) > ratio(ink('light', '#111827')) ? 'dark' : 'light';
}
const CSS_NUMBER = /^[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?$/i;
const CSS_ANGLE = /^([+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?)(deg|rad|grad|turn)?$/i;
const NAMED_COLORS: Readonly<Record<string, number>> = {
  aliceblue: 0xf0f8ff, antiquewhite: 0xfaebd7, aqua: 0x00ffff, aquamarine: 0x7fffd4, azure: 0xf0ffff,
  beige: 0xf5f5dc, bisque: 0xffe4c4, black: 0x000000, blanchedalmond: 0xffebcd, blue: 0x0000ff,
  blueviolet: 0x8a2be2, brown: 0xa52a2a, burlywood: 0xdeb887, cadetblue: 0x5f9ea0, chartreuse: 0x7fff00,
  chocolate: 0xd2691e, coral: 0xff7f50, cornflowerblue: 0x6495ed, cornsilk: 0xfff8dc, crimson: 0xdc143c,
  cyan: 0x00ffff, darkblue: 0x00008b, darkcyan: 0x008b8b, darkgoldenrod: 0xb8860b, darkgray: 0xa9a9a9,
  darkgreen: 0x006400, darkgrey: 0xa9a9a9, darkkhaki: 0xbdb76b, darkmagenta: 0x8b008b, darkolivegreen: 0x556b2f,
  darkorange: 0xff8c00, darkorchid: 0x9932cc, darkred: 0x8b0000, darksalmon: 0xe9967a, darkseagreen: 0x8fbc8f,
  darkslateblue: 0x483d8b, darkslategray: 0x2f4f4f, darkslategrey: 0x2f4f4f, darkturquoise: 0x00ced1, darkviolet: 0x9400d3,
  deeppink: 0xff1493, deepskyblue: 0x00bfff, dimgray: 0x696969, dimgrey: 0x696969, dodgerblue: 0x1e90ff,
  firebrick: 0xb22222, floralwhite: 0xfffaf0, forestgreen: 0x228b22, fuchsia: 0xff00ff, gainsboro: 0xdcdcdc,
  ghostwhite: 0xf8f8ff, gold: 0xffd700, goldenrod: 0xdaa520, gray: 0x808080, green: 0x008000,
  greenyellow: 0xadff2f, grey: 0x808080, honeydew: 0xf0fff0, hotpink: 0xff69b4, indianred: 0xcd5c5c,
  indigo: 0x4b0082, ivory: 0xfffff0, khaki: 0xf0e68c, lavender: 0xe6e6fa, lavenderblush: 0xfff0f5,
  lawngreen: 0x7cfc00, lemonchiffon: 0xfffacd, lightblue: 0xadd8e6, lightcoral: 0xf08080, lightcyan: 0xe0ffff,
  lightgoldenrodyellow: 0xfafad2, lightgray: 0xd3d3d3, lightgreen: 0x90ee90, lightgrey: 0xd3d3d3, lightpink: 0xffb6c1,
  lightsalmon: 0xffa07a, lightseagreen: 0x20b2aa, lightskyblue: 0x87cefa, lightslategray: 0x778899, lightslategrey: 0x778899,
  lightsteelblue: 0xb0c4de, lightyellow: 0xffffe0, lime: 0x00ff00, limegreen: 0x32cd32, linen: 0xfaf0e6,
  magenta: 0xff00ff, maroon: 0x800000, mediumaquamarine: 0x66cdaa, mediumblue: 0x0000cd, mediumorchid: 0xba55d3,
  mediumpurple: 0x9370db, mediumseagreen: 0x3cb371, mediumslateblue: 0x7b68ee, mediumspringgreen: 0x00fa9a, mediumturquoise: 0x48d1cc,
  mediumvioletred: 0xc71585, midnightblue: 0x191970, mintcream: 0xf5fffa, mistyrose: 0xffe4e1, moccasin: 0xffe4b5,
  navajowhite: 0xffdead, navy: 0x000080, oldlace: 0xfdf5e6, olive: 0x808000, olivedrab: 0x6b8e23,
  orange: 0xffa500, orangered: 0xff4500, orchid: 0xda70d6, palegoldenrod: 0xeee8aa, palegreen: 0x98fb98,
  paleturquoise: 0xafeeee, palevioletred: 0xdb7093, papayawhip: 0xffefd5, peachpuff: 0xffdab9, peru: 0xcd853f,
  pink: 0xffc0cb, plum: 0xdda0dd, powderblue: 0xb0e0e6, purple: 0x800080, rebeccapurple: 0x663399,
  red: 0xff0000, rosybrown: 0xbc8f8f, royalblue: 0x4169e1, saddlebrown: 0x8b4513, salmon: 0xfa8072,
  sandybrown: 0xf4a460, seagreen: 0x2e8b57, seashell: 0xfff5ee, sienna: 0xa0522d, silver: 0xc0c0c0,
  skyblue: 0x87ceeb, slateblue: 0x6a5acd, slategray: 0x708090, slategrey: 0x708090, snow: 0xfffafa,
  springgreen: 0x00ff7f, steelblue: 0x4682b4, tan: 0xd2b48c, teal: 0x008080, thistle: 0xd8bfd8,
  tomato: 0xff6347, turquoise: 0x40e0d0, violet: 0xee82ee, wheat: 0xf5deb3, white: 0xffffff,
  whitesmoke: 0xf5f5f5, yellow: 0xffff00, yellowgreen: 0x9acd32,
};
function clamp01(v: number): number { return v < 0 ? 0 : v > 1 ? 1 : v; }
function srgbLuminance(r: number, g: number, b: number): number {
  const lin = (v: number) => {
    const c = clamp01(v);
    return c <= .04045 ? c / 12.92 : ((c + .055) / 1.055) ** 2.4;
  };
  return lin(r) * .2126 + lin(g) * .7152 + lin(b) * .0722;
}
type CssColor = { r: number; g: number; b: number; a: number };
const TRANSPARENT: CssColor = { r: 0, g: 0, b: 0, a: 0 };
const PAPER: CssColor = { r: 1, g: 1, b: 1, a: 1 };

function compositeOver(fg: CssColor, bg: CssColor): CssColor {
  if (!fg.a) return bg;
  if (fg.a === 1) return fg;
  const back = bg.a * (1 - fg.a), a = fg.a + back;
  return {
    r: (fg.r * fg.a + bg.r * back) / a,
    g: (fg.g * fg.a + bg.g * back) / a,
    b: (fg.b * fg.a + bg.b * back) / a,
    a,
  };
}

function oklabToColor(L: number, a: number, b: number, alpha: number): CssColor {
  const l_ = L + .3963377774 * a + .2158037573 * b;
  const m_ = L - .1055613458 * a - .0638541728 * b;
  const s_ = L - .0894841775 * a - 1.2914855480 * b;
  const l = l_ * l_ * l_, m = m_ * m_ * m_, s = s_ * s_ * s_;
  const srgb = (value: number) => {
    const c = clamp01(value);
    return c <= .0031308 ? c * 12.92 : 1.055 * c ** (1 / 2.4) - .055;
  };
  return {
    r: srgb(4.0767416621 * l - 3.3077115913 * m + .2309699292 * s),
    g: srgb(-1.2684380046 * l + 2.6097574011 * m - .3413193965 * s),
    b: srgb(-.0041960863 * l - .7034186147 * m + 1.7076147010 * s),
    a: alpha,
  };
}
function parseNumericOrPercent(token: string, percentScale: number): number | null {
  if (token.toLowerCase() === 'none') return 0;
  const pct = token.endsWith('%');
  const raw = pct ? token.slice(0, -1) : token;
  if (!CSS_NUMBER.test(raw)) return null;
  const value = Number(raw);
  if (!Number.isFinite(value)) return null;
  return pct ? (value / 100) * percentScale : value;
}
function parseAngleDeg(token: string): number | null {
  if (token.toLowerCase() === 'none') return 0;
  const match = CSS_ANGLE.exec(token);
  if (!match) return null;
  const value = Number(match[1]);
  if (!Number.isFinite(value)) return null;
  switch ((match[2] ?? 'deg').toLowerCase()) {
    case 'deg': return value;
    case 'rad': return value * (180 / Math.PI);
    case 'grad': return value * .9;
    case 'turn': return value * 360;
    default: return null;
  }
}
function parseFunctionalArgs(body: string, allowComma: boolean): { channels: string[]; alpha: number } | null {
  const trimmed = body.trim();
  if (!trimmed) return null;
  let main: string[], alpha: string | undefined;
  if (trimmed.includes(',')) {
    if (!allowComma || trimmed.includes('/')) return null;
    const parts = trimmed.split(',').map(part => part.trim());
    if (parts.length !== 3 && parts.length !== 4) return null;
    if (parts.some(part => !part)) return null;
    main = parts.slice(0, 3);
    alpha = parts[3];
  } else {
    const slash = trimmed.split('/');
    if (slash.length > 2) return null;
    main = slash[0].trim().split(/\s+/).filter(Boolean);
    if (main.length !== 3) return null;
    alpha = slash[1]?.trim();
    if (slash.length === 2 && !alpha) return null;
  }
  const parsed = alpha === undefined ? 1 : parseNumericOrPercent(alpha, 1);
  return parsed === null ? null : { channels: main, alpha: clamp01(parsed) };
}

function parseCssColor(value: string): CssColor | null {
  const input = value.trim();
  const hex = /^#([\da-f]{3,4}|[\da-f]{6}|[\da-f]{8})(?=$|[\s!])/i.exec(input);
  if (hex) {
    const h = hex[1].length <= 4 ? [...hex[1]].map(digit => digit + digit).join('') : hex[1];
    const channel = (i: number) => parseInt(h.slice(i, i + 2), 16) / 255;
    return { r: channel(0), g: channel(2), b: channel(4), a: h.length === 8 ? channel(6) : 1 };
  }
  const fnMatch = /^(rgba?|hsla?|oklch|oklab)\(([^()]{1,120})\)(?=$|[\s!])/i.exec(input);
  if (fnMatch) {
    const fn = fnMatch[1].toLowerCase(), body = fnMatch[2];
    const parsed = parseFunctionalArgs(body, fn === 'rgb' || fn === 'rgba' || fn === 'hsl' || fn === 'hsla');
    if (!parsed) return null;
    const { channels: args, alpha } = parsed;
    if (fn === 'rgb' || fn === 'rgba') {
      const channels = args.map(token => {
        if (token.toLowerCase() === 'none') return 0;
        const pct = token.endsWith('%');
        const raw = pct ? token.slice(0, -1) : token;
        if (!CSS_NUMBER.test(raw)) return NaN;
        const n = Number(raw);
        if (!Number.isFinite(n) || n < 0 || n > (pct ? 100 : 255)) return NaN;
        return pct ? n / 100 : n / 255;
      });
      return channels.some(Number.isNaN) ? null : { r: channels[0], g: channels[1], b: channels[2], a: alpha };
    }
    if (fn === 'hsl' || fn === 'hsla') {
      const deg = parseAngleDeg(args[0]);
      const sat = parseNumericOrPercent(args[1], 100);
      const lig = parseNumericOrPercent(args[2], 100);
      if (deg === null || sat === null || lig === null) return null;
      const h = ((deg % 360) + 360) % 360;
      const s = clamp01(sat / 100), l = clamp01(lig / 100);
      const a = s * Math.min(l, 1 - l);
      const channel = (n: number) => {
        const k = (n + h / 30) % 12;
        return l - a * Math.max(-1, Math.min(k - 3, 9 - k, 1));
      };
      return { r: channel(0), g: channel(8), b: channel(4), a: alpha };
    }
    if (fn === 'oklab') {
      const L = parseNumericOrPercent(args[0], 1);
      const a = parseNumericOrPercent(args[1], .4);
      const b = parseNumericOrPercent(args[2], .4);
      if (L === null || a === null || b === null) return null;
      return oklabToColor(clamp01(L), a, b, alpha);
    }
    if (fn === 'oklch') {
      const L = parseNumericOrPercent(args[0], 1);
      const C = parseNumericOrPercent(args[1], .4);
      const deg = parseAngleDeg(args[2]);
      if (L === null || C === null || deg === null) return null;
      const chroma = Math.max(0, C), rad = deg * (Math.PI / 180);
      return oklabToColor(clamp01(L), chroma * Math.cos(rad), chroma * Math.sin(rad), alpha);
    }
    return null;
  }
  const word = /^([a-z]+)(?=$|[\s!])/i.exec(input);
  if (word) {
    const key = word[1].toLowerCase();
    if (key === 'transparent') return TRANSPARENT;
    if (Object.prototype.hasOwnProperty.call(NAMED_COLORS, key)) {
      const rgb = NAMED_COLORS[key];
      return { r: ((rgb >> 16) & 255) / 255, g: ((rgb >> 8) & 255) / 255, b: (rgb & 255) / 255, a: 1 };
    }
  }
  return null;
}

/** Relative luminance of a parsed CSS color's RGB channels, or null when unrecognized or fully transparent. */
export function colorLuminance(value: string): number | null {
  const color = parseCssColor(value);
  return color?.a ? srgbLuminance(color.r, color.g, color.b) : null;
}
const isSpace = (ch: string | undefined): boolean => ch === ' ' || ch === '\t' || ch === '\n' || ch === '\r' || ch === '\f';
type ScannedTag = { name: string; attrs: Map<string, string> };
type ScannedSurface = { tag: ScannedTag; content: SurfaceContent };
type SurfaceContent = { children: ScannedSurface[]; elementCount: number };
const SURFACE_TAGS = new Set(['main', 'section', 'article', 'div']);
const VOID_TAGS = new Set(['area', 'base', 'br', 'col', 'embed', 'hr', 'img', 'input', 'link', 'meta', 'param', 'source', 'track', 'wbr']);
const MAX_SURFACE_CHILDREN = 16;
const MAX_SURFACE_NODES = 96;
const MAX_TRANSPARENT_DEPTH = 6;
/** Reads one start tag whose `<` sits at `from`; `end` is the index after its `>`, or -1 when the source ends first
 *  (nothing later can then close a tag). One forward pass, quotes respected, so a run of unclosed `<html ` stays linear. */
function scanTag(source: string, from: number): { tag: ScannedTag | null; end: number } {
  const length = source.length;
  let i = from + 1;
  const nameStart = i;
  while (i < length && /[a-z0-9_-]/i.test(source[i])) i++;
  const name = source.slice(nameStart, i).toLowerCase();
  const attrs = new Map<string, string>();
  while (i < length && source[i] !== '>') {
    if (isSpace(source[i]) || source[i] === '/') { i++; continue; }
    const keyStart = i;
    while (i < length && !isSpace(source[i]) && source[i] !== '=' && source[i] !== '>' && source[i] !== '/') i++;
    if (i === keyStart) { i++; continue; }
    const key = source.slice(keyStart, i).toLowerCase();
    while (isSpace(source[i])) i++;
    let value = '';
    if (source[i] === '=') {
      i++;
      while (isSpace(source[i])) i++;
      const quote = source[i];
      if (quote === '"' || quote === "'") {
        const close = source.indexOf(quote, i + 1);
        if (close < 0) return { tag: null, end: -1 };
        value = source.slice(i + 1, close);
        i = close + 1;
      } else {
        const valueStart = i;
        while (i < length && !isSpace(source[i]) && source[i] !== '>') i++;
        value = source.slice(valueStart, i);
      }
    }
    if (!attrs.has(key)) attrs.set(key, value);
  }
  if (i >= length) return { tag: null, end: -1 };
  return { tag: name ? { name, attrs } : null, end: i + 1 };
}
/** Strips CSS `/* ... *\/` comments in one linear pass while respecting quoted string literals. */
function stripCssComments(css: string): string {
  let out = '', i = 0, quote = '';
  const len = css.length;
  while (i < len) {
    const ch = css[i];
    if (quote) {
      out += ch;
      if (ch === '\\' && i + 1 < len) out += css[++i];
      else if (ch === quote) quote = '';
      i++;
      continue;
    }
    if (ch === '"' || ch === "'") { quote = ch; out += ch; i++; continue; }
    if (ch === '/' && css[i + 1] === '*') {
      const end = css.indexOf('*/', i + 2);
      out += ' ';
      if (end < 0) break;
      i = end + 2;
      continue;
    }
    out += ch;
    i++;
  }
  return out;
}
/** The `html`, `meta` and `body` start tags plus styles and likely page surfaces, each character visited once. */
function scanThemeSource(source: string): { tags: ScannedTag[]; styles: string[]; content: SurfaceContent } {
  const tags: ScannedTag[] = [], styles: string[] = [];
  const content: SurfaceContent = { children: [], elementCount: 0 };
  const open: { name: string; surface?: ScannedSurface }[] = [];
  let surfaceCount = 0;
  const lower = source.toLowerCase();
  for (let at = source.indexOf('<'); at >= 0;) {
    if (source.startsWith('<!--', at)) {
      const close = source.indexOf('-->', at + 4);
      if (close < 0) break;
      at = source.indexOf('<', close + 3);
      continue;
    }
    const { tag, end } = scanTag(source, at);
    if (end < 0) break;
    if (tag) {
      if (tag.name === 'html' || tag.name === 'meta' || tag.name === 'body') tags.push(tag);
      if (tag.name === 'plaintext') break;
      if (['style', 'script', 'title', 'textarea', 'template', 'noscript', 'xmp', 'noembed', 'noframes', 'iframe'].includes(tag.name)) {
        const closingTag = `</${tag.name}`;
        let close = lower.indexOf(closingTag, end);
        while (close >= 0) {
          const boundary = lower[close + closingTag.length];
          if (boundary === '>' || boundary === '/' || isSpace(boundary)) break;
          close = lower.indexOf(closingTag, close + closingTag.length);
        }
        if (tag.name === 'style') styles.push(close < 0 ? source.slice(end) : source.slice(end, close));
        if (close < 0) break;
        const after = source.indexOf('>', close + tag.name.length + 2);
        if (after < 0) break;
        at = source.indexOf('<', after + 1);
        continue;
      }
      if (tag.name === 'body') { open.length = 0; content.children = []; content.elementCount = 0; }
      else if (!['html', 'head', 'meta', 'base', 'link'].includes(tag.name)) {
        const parent = open.length === 0 ? content : open.at(-1)?.surface?.content;
        if (parent && !tag.attrs.has('hidden')) parent.elementCount++;
        let surface: ScannedSurface | undefined;
        if (parent && parent.children.length < MAX_SURFACE_CHILDREN && surfaceCount < MAX_SURFACE_NODES
          && open.length <= MAX_TRANSPARENT_DEPTH
          && (SURFACE_TAGS.has(tag.name) || tag.attrs.get('role') === 'main' || ['app', 'root'].includes(tag.attrs.get('id') ?? ''))) {
          surface = { tag, content: { children: [], elementCount: 0 } };
          parent.children.push(surface);
          surfaceCount++;
        }
        if (!VOID_TAGS.has(tag.name)) open.push({ name: tag.name, surface });
      }
    } else if (source[at + 1] === '/') {
      const name = lower.slice(at + 2, end - 1).trim();
      if (open.at(-1)?.name === name) open.pop();
    }
    at = source.indexOf('<', end);
  }
  return { tags, styles, content };
}
/** Split only outside CSS functions, attributes and strings. */
function topLevelParts(value: string, separator: (ch: string) => boolean): string[] {
  const parts: string[] = [];
  let start = 0, depth = 0, quote = '';
  for (let i = 0; i < value.length; i++) {
    const ch = value[i];
    if (ch === '\\') { i++; continue; }
    if (quote) { if (ch === quote) quote = ''; continue; }
    if (ch === '"' || ch === "'") { quote = ch; continue; }
    if (ch === '(' || ch === '[') depth++;
    else if (ch === ')' || ch === ']') depth--;
    else if (depth === 0 && separator(ch)) { parts.push(value.slice(start, i)); start = i + 1; }
  }
  parts.push(value.slice(start));
  return parts;
}
/** The declaration blocks of top-level `html`/`body`/`:root` rules (`html, body { … }`): one pass over the braces. */
function rootRuleBlocks(source: string): { selector: string; block: string }[] {
  const css = stripCssComments(source);
  const blocks: { selector: string; block: string }[] = [];
  let delimiter = -1, open = -1, selector = '', depth = 0, paren = 0, quote = '';
  for (let i = 0; i < css.length; i++) {
    const ch = css[i];
    if (quote) {
      if (ch === '\\') { i++; continue; }
      if (ch === quote) quote = '';
      continue;
    }
    if (ch === '"' || ch === "'") { quote = ch; continue; }
    if (ch === '(' || ch === '[') { paren++; continue; }
    if (ch === ')' || ch === ']') { paren--; continue; }
    if (paren) continue;
    if (ch === '{') {
      if (depth === 0) {
        selector = css.slice(delimiter + 1, i).trim();
        open = i;
      }
      depth++;
      delimiter = i;
    } else if (ch === '}') {
      if (depth > 0) depth--;
      if (depth === 0) {
        if (open >= 0 && !selector.startsWith('@')) blocks.push({ selector, block: css.slice(open + 1, i) });
        open = -1;
      }
      delimiter = i;
    } else if (depth === 0 && ch === ';') {
      delimiter = i;
    }
  }
  return blocks;
}
function parseColorScheme(value: string): BoardTheme | 'normal' | undefined {
  const cleaned = value.replace(/!\s*important\b/i, '').trim().toLowerCase();
  if (!cleaned) return undefined;
  const tokens = cleaned.split(/\s+/);
  if (tokens.includes('normal')) return 'normal';
  const hasDark = tokens.includes('dark'), hasLight = tokens.includes('light');
  if (hasDark && !hasLight) return 'dark';
  if (hasLight) return 'light';
  return undefined;
}
const INLINE_SPECIFICITY = 1_000_000;
const IMPORTANT_BONUS = 10_000_000;
type Cascaded<T> = { priority: number; value: T };
type Background = { shorthand: boolean; value: string };
type RootStyles = {
  background?: Cascaded<Background>;
  backgroundHint?: Cascaded<CssColor>;
  dimensions?: Map<string, Cascaded<string>>;
  scheme?: Cascaded<BoardTheme | 'normal'>;
  variables: Map<string, Cascaded<string>>;
};
type RootElementMeta = { tag: string; id: string; classes: Set<string>; attrs: Map<string, string> };

/** Undefined means the static scan could not classify the declaration. */
function backgroundColor(value: string, shorthand: boolean): CssColor | undefined {
  const parts = shorthand ? topLevelParts(value, ch => isSpace(ch) || ch === '/' || ch === ',').filter(Boolean) : [value];
  const color = parts.map(parseCssColor).find(part => part !== null);
  if (color) return color;
  if (/^(initial|unset)$/.test(value)
    || (shorthand && parts.some(part => /^(none$|url\(|(?:repeating-)?(?:linear|radial|conic)-gradient\()/.test(part)))) return TRANSPARENT;
  return undefined;
}

const VARIABLE = /^--[\w\u0080-\uffff-]+$/;
const VARIABLE_FUNCTION = /(?<![\w\u0080-\uffff\\-])var\(/i;
type VariableLookup = (name: string) => string | undefined;

/** Substitute only real var() calls. Bound nesting and expansion for authored input. */
function substituteVariables(value: string, resolve: VariableLookup, depth = 0): string | undefined {
  if (depth >= 64) return undefined;
  const tokens = /"(?:\\[\s\S]|[^"\\])*"|'(?:\\[\s\S]|[^'\\])*'|(?<![\w\u0080-\uffff\\-])var\(/gi;
  let end = 0, result = '', missing = false;
  for (const token of value.matchAll(tokens)) {
    const start = token.index!;
    if (start < end || token[0].length !== 4 || !/^var/i.test(token[0])) continue;
    const from = start + 4;
    let close = from, nesting = 1, quote = '';
    for (; close < value.length; close++) {
      const ch = value[close];
      if (ch === '\\') { close++; continue; }
      if (quote) { if (ch === quote) quote = ''; continue; }
      if (ch === '"' || ch === "'") quote = ch;
      else if (ch === '(') nesting++;
      else if (ch === ')' && --nesting === 0) break;
    }
    if (nesting !== 0) return undefined;
    const [rawName, ...parts] = topLevelParts(value.slice(from, close), ch => ch === ',');
    const name = rawName.trim();
    if (!VARIABLE.test(name)) return undefined;
    const primary = resolve(name);
    // Fallback references also participate in custom-property dependency cycles.
    const fallback = parts.length ? substituteVariables(parts.join(',').trim(), resolve, depth + 1) : undefined;
    const replacement = primary ?? fallback;
    missing ||= replacement === undefined;
    result += value.slice(end, start) + (replacement ?? '');
    if (result.length > THEME_SCAN_MAX) return undefined;
    end = close + 1;
  }
  return missing || result.length + value.length - end > THEME_SCAN_MAX ? undefined : result + value.slice(end);
}

/** Inherited variables are already resolved on the parent, before body declarations can shadow them. */
function rootVariables(styles: RootStyles, inherited?: VariableLookup): VariableLookup {
  const active = new Set<string>(), cycles = new Set<string>(), cache = new Map<string, string | undefined>();
  let remaining = THEME_SCAN_MAX * 2;
  function resolve(name: string): string | undefined {
    const raw = styles.variables.get(name)?.value;
    if (raw === undefined || /^(inherit|unset)$/i.test(raw)) return inherited?.(name);
    if (cache.has(name)) return cache.get(name);
    if (active.has(name)) {
      let inCycle = false;
      for (const entry of active) {
        inCycle ||= entry === name;
        if (inCycle) cycles.add(entry);
      }
      return undefined;
    }
    if (active.size >= 64 || /^(initial|revert|revert-layer)$/i.test(raw)) return undefined;
    active.add(name);
    const value = substituteVariables(raw, resolve);
    active.delete(name);
    remaining -= value?.length ?? 0;
    const resolved = remaining < 0 || cycles.has(name) ? undefined : value;
    cache.set(name, resolved);
    return resolved;
  }
  return resolve;
}

function resolvedBackground(styles: RootStyles, lookup: VariableLookup): CssColor {
  const background = styles.background?.value;
  if (!background) return TRANSPARENT;
  const value = substituteVariables(background.value, lookup);
  const color = value === undefined ? undefined : backgroundColor(value.toLowerCase(), background.shorthand);
  // A literal declaration can seed the preview when a token's value is only supplied at render time.
  return color ?? styles.backgroundHint?.value ?? TRANSPARENT;
}

function makeRootMeta(tag: string, scanned: ScannedTag | undefined): RootElementMeta {
  const attrs = scanned?.attrs ?? new Map<string, string>();
  const id = attrs.get('id')?.trim() ?? '';
  const classes = new Set((attrs.get('class') ?? '').trim().split(/\s+/).filter(Boolean));
  return { tag, id, classes, attrs };
}
function matchAttrSelector(raw: string, el: RootElementMeta): boolean {
  const inner = raw.slice(1, -1).trim();
  if (!inner) return false;
  const m = /^([a-z0-9_-]+)(?:\s*([~|^$*]?=)\s*(?:"([^"]*)"|'([^']*)'|([^\s\]"']+))(?:\s+([is]))?)?$/i.exec(inner);
  if (!m) return false;
  const key = m[1].toLowerCase();
  if (!el.attrs.has(key)) return false;
  if (!m[2]) return true;
  const op = m[2], flag = m[6]?.toLowerCase();
  let actual = el.attrs.get(key) ?? '', expected = m[3] ?? m[4] ?? m[5] ?? '';
  if (flag === 'i') { actual = actual.toLowerCase(); expected = expected.toLowerCase(); }
  switch (op) {
    case '=': return actual === expected;
    case '~=': return expected.length > 0 && !/\s/.test(expected) && actual.trim().split(/\s+/).includes(expected);
    case '|=': return actual === expected || actual.startsWith(`${expected}-`);
    case '^=': return expected.length > 0 && actual.startsWith(expected);
    case '$=': return expected.length > 0 && actual.endsWith(expected);
    case '*=': return expected.length > 0 && actual.includes(expected);
    default: return false;
  }
}
/** Matches one compound selector (no combinators) against `el` (`html` or `body`), returning CSS specificity or null. */
function matchCompoundSelector(raw: string, el: RootElementMeta, depth = 0): number | null {
  const s = raw.trim();
  if (!s || depth > 2) return null;
  let i = 0, spec = 0;
  const len = s.length;
  const readIdent = (): string => {
    const start = i;
    while (i < len) {
      const ch = s[i];
      if (ch === '\\' && i + 1 < len) { i += 2; continue; }
      if (/[a-z0-9_-]/i.test(ch) || ch.charCodeAt(0) >= 0x80) { i++; continue; }
      break;
    }
    return s.slice(start, i).replace(/\\(.)/g, '$1');
  };
  if (s[i] === '*') {
    i++;
  } else if (/[a-z]/i.test(s[i])) {
    const typeName = readIdent().toLowerCase();
    if (typeName !== el.tag) return null;
    spec += 1;
  }
  while (i < len) {
    const ch = s[i];
    if (ch === '.') {
      i++;
      const cls = readIdent();
      if (!cls || !el.classes.has(cls)) return null;
      spec += 100;
    } else if (ch === '#') {
      i++;
      const id = readIdent();
      if (!id || el.id !== id) return null;
      spec += 10_000;
    } else if (ch === '[') {
      let end = i + 1, quote = '';
      while (end < len) {
        const c = s[end];
        if (quote) { if (c === '\\') end++; else if (c === quote) quote = ''; }
        else if (c === '"' || c === "'") quote = c;
        else if (c === ']') break;
        end++;
      }
      if (end >= len) return null;
      if (!matchAttrSelector(s.slice(i, end + 1), el)) return null;
      spec += 100;
      i = end + 1;
    } else if (ch === ':') {
      if (s[i + 1] === ':') return null; // pseudo-element
      i++;
      const pseudo = readIdent().toLowerCase();
      if (!pseudo) return null;
      if (s[i] === '(') {
        let end = i + 1, paren = 1, quote = '';
        while (end < len && paren > 0) {
          const c = s[end];
          if (quote) { if (c === '\\') end++; else if (c === quote) quote = ''; }
          else if (c === '"' || c === "'") quote = c;
          else if (c === '(') paren++;
          else if (c === ')') paren--;
          end++;
        }
        if (paren !== 0) return null;
        const inner = s.slice(i + 1, end - 1);
        i = end;
        const branches = topLevelParts(inner, c => c === ',').map(p => p.trim()).filter(Boolean);
        if (pseudo === 'where' || pseudo === 'is') {
          let best: number | null = null;
          for (const branch of branches) {
            const matched = matchCompoundSelector(branch, el, depth + 1);
            if (matched !== null && (best === null || matched > best)) best = matched;
          }
          if (best === null) return null;
          if (pseudo === 'is') spec += best;
        } else if (pseudo === 'not') {
          let highest = 0;
          for (const branch of branches) {
            const matched = matchCompoundSelector(branch, el, depth + 1);
            if (matched !== null) return null;
            highest = Math.max(highest, 100);
          }
          spec += highest;
        } else {
          return null;
        }
      } else if (pseudo === 'root') {
        if (el.tag !== 'html') return null;
        spec += 100;
      } else {
        return null;
      }
    } else {
      return null;
    }
  }
  return spec;
}
/** Splits a complex selector into compound parts separated only by descendant (whitespace) or child (`>`) combinators.
 *  Returns null if another combinator (`+`, `~`) or >2 parts appear (cannot target `html` or `body`). */
function splitRootSelector(selector: string): string[] | null {
  const trimmed = selector.trim();
  if (!trimmed) return null;
  const parts: string[] = [];
  let start = 0, depth = 0, quote = '';
  for (let i = 0; i < trimmed.length; i++) {
    const ch = trimmed[i];
    if (ch === '\\') { i++; continue; }
    if (quote) { if (ch === quote) quote = ''; continue; }
    if (ch === '"' || ch === "'") { quote = ch; continue; }
    if (ch === '(' || ch === '[') { depth++; continue; }
    if (ch === ')' || ch === ']') { depth--; continue; }
    if (depth !== 0) continue;
    if (ch === '+' || ch === '~') return null;
    if (ch === '>' || isSpace(ch)) {
      const piece = trimmed.slice(start, i).trim();
      if (piece) parts.push(piece);
      while (i + 1 < trimmed.length && (isSpace(trimmed[i + 1]) || trimmed[i + 1] === '>')) {
        if (trimmed[i + 1] === '+' || trimmed[i + 1] === '~') return null;
        i++;
      }
      start = i + 1;
      if (parts.length > 2) return null;
    }
  }
  const tail = trimmed.slice(start).trim();
  if (tail) parts.push(tail);
  return parts.length >= 1 && parts.length <= 2 ? parts : null;
}

/** Each element has its own cascade. A painted body covers the root's background. */
function scanRootBlock(block: string, state: RootStyles, specificity: number): void {
  const css = stripCssComments(block);
  let start = 0, depth = 0, paren = 0, quote = '';
  const consume = (raw: string) => {
    const colon = raw.indexOf(':');
    if (colon < 0) return;
    const name = raw.slice(0, colon).trim();
    const property = name.toLowerCase();
    const declaration = raw.slice(colon + 1).trim();
    const important = /!\s*important$/i;
    const priority = specificity + (important.test(declaration) ? IMPORTANT_BONUS : 0);
    const value = declaration.replace(important, '').trim();
    if (VARIABLE.test(name)) {
      const previous = state.variables.get(name);
      if (!previous || previous.priority <= priority) state.variables.set(name, { priority, value });
    } else if (property === 'background' || property === 'background-color') {
      const shorthand = property === 'background';
      const literal = backgroundColor(value.toLowerCase(), shorthand);
      if (literal !== undefined && (!state.backgroundHint || state.backgroundHint.priority <= priority)) {
        state.backgroundHint = { priority, value: literal };
      }
      if ((!state.background || state.background.priority <= priority) && (literal !== undefined || VARIABLE_FUNCTION.test(value))) {
        state.background = { priority, value: { shorthand, value } };
      }
    } else if (state.dimensions && ['display', 'width', 'max-width', 'inline-size', 'max-inline-size',
      'height', 'max-height', 'block-size', 'max-block-size', 'visibility', 'opacity'].includes(property)) {
      const previous = state.dimensions.get(property);
      if (!previous || previous.priority <= priority) state.dimensions.set(property, { priority, value });
    } else if (property === 'color-scheme') {
      const parsed = parseColorScheme(value);
      if (parsed && (!state.scheme || state.scheme.priority <= priority)) state.scheme = { priority, value: parsed };
    }
  };
  for (let i = 0; i <= css.length; i++) {
    const ch = css[i];
    if (quote) {
      if (ch === '\\') { i++; continue; }
      if (ch === quote) quote = '';
      continue;
    }
    if (ch === '"' || ch === "'") { quote = ch; continue; }
    if (ch === '(') { paren++; continue; }
    if (ch === ')' && paren > 0) { paren--; continue; }
    if (ch === '{') { depth++; continue; }
    if (ch === '}') {
      if (depth > 0) depth--;
      if (depth === 0) start = i + 1;
      continue;
    }
    if (depth === 0 && paren === 0 && (ch === ';' || i === css.length)) {
      consume(css.slice(start, i));
      start = i + 1;
    }
  }
}
const declaredTheme = (value: string | undefined): BoardTheme | undefined => {
  const word = value?.trim().toLowerCase().split(/\s/, 1)[0];
  return word === 'dark' || word === 'light' ? word : undefined;
};
function explicitAuthoredThemeFromTags(tags: ScannedTag[]): BoardTheme | undefined {
  return declaredTheme(tags.find(tag => tag.name === 'html')?.attrs.get('data-theme'))
    ?? declaredTheme(tags.find(tag => tag.name === 'body')?.attrs.get('data-theme'))
    ?? declaredTheme(tags.find(tag => tag.name === 'meta' && tag.attrs.get('name')?.trim().toLowerCase() === 'artboard-theme')?.attrs.get('content'));
}
/** Explicit theme authored in the board's HTML (`<html data-theme="…">`, `<body data-theme="…">`, or
 *  `<meta name="artboard-theme" content="…">`), ignoring comments and scripts. When defined, Studio's post-load
 *  rendered-background probe must never override it. */
export function explicitAuthoredTheme(html: string): BoardTheme | undefined {
  const { tags } = scanThemeSource(html.slice(0, THEME_SCAN_MAX));
  return explicitAuthoredThemeFromTags(tags);
}
/** The theme a board's own source declares when its placement names none: explicit `data-theme` on `<html>`/`<body>`,
 *  `<meta name="artboard-theme" content="dark">`, an explicit dark `background`/`background-color` on `html`, `body`
 *  or `:root` (including class/id/attribute/compound selectors such as `.dark-page`, `body.dark-page`, `html.dark body`,
 *  evaluated with CSS specificity, `!important`, and cascade order across stylesheets and inline styles), or
 *  `color-scheme: dark` when no explicit background luminance is declared. Undefined when it declares nothing dark,
 *  so a dark board never wears "Light". Linear in the scanned head, so a pathological board cannot stall the page. */
export function inferBoardTheme(html: string, colors?: DesignTokens['colors'], extra?: DesignTokens['extra']): BoardTheme | undefined {
  const { tags, styles, content } = scanThemeSource(html.slice(0, THEME_SCAN_MAX));
  const declared = explicitAuthoredThemeFromTags(tags);
  if (declared) return declared;
  const htmlTag = tags.find(tag => tag.name === 'html');
  const bodyTag = tags.find(tag => tag.name === 'body');
  const htmlEl = makeRootMeta('html', htmlTag);
  const bodyEl = makeRootMeta('body', bodyTag);
  const metaScheme = parseColorScheme(
    tags.find(tag => tag.name === 'meta' && tag.attrs.get('name')?.trim().toLowerCase() === 'color-scheme')?.attrs.get('content') ?? '',
  );
  type Rule = { selectors: string[][]; block: string };
  const rules: Rule[] = styles.flatMap(css => rootRuleBlocks(css).map(({ selector, block }) => ({
    selectors: topLevelParts(selector, ch => ch === ',').flatMap(item => {
      const parts = splitRootSelector(item);
      return parts ? [parts] : [];
    }),
    block,
  })));
  function cascade(el: RootElementMeta, parents: RootElementMeta[], inline: string, dimensions?: RootStyles['dimensions']): RootStyles {
    const state: RootStyles = { variables: new Map(), dimensions };
    for (const { selectors, block } of rules) {
      let best = -1;
      for (const parts of selectors) {
        const last = matchCompoundSelector(parts.at(-1)!, el);
        if (last === null) continue;
        if (parts.length === 1) best = Math.max(best, last);
        else for (const parent of parents) {
          const first = matchCompoundSelector(parts[0], parent);
          if (first !== null) best = Math.max(best, first + last);
        }
      }
      if (best >= 0) scanRootBlock(block, state, best);
    }
    scanRootBlock(decodeHtmlEntities(inline), state, INLINE_SPECIFICITY);
    return state;
  }
  const root = cascade(htmlEl, [], htmlTag?.attrs.get('style') ?? '');
  const body = cascade(bodyEl, [htmlEl], bodyTag?.attrs.get('style') ?? '');
  const rootLookup = rootVariables(root), bodyLookup = rootVariables(body, rootLookup);
  const width = artboardWidth(html), height = artboardHeight(html);
  const page = compositeOver(resolvedBackground(body, bodyLookup), resolvedBackground(root, rootLookup));
  // Over painted page chrome, infer only an unambiguous primary block from source. The live probe measures
  // responsive sizing and siblings that make coverage ambiguous.
  function wrapperPaint(group: SurfaceContent, parents: RootElementMeta[], inherited: VariableLookup): CssColor {
    if (page.a && group.elementCount !== 1) return TRANSPARENT;
    let best = TRANSPARENT;
    for (const { tag, content } of group.children) {
      if (tag.attrs.has('hidden')) continue;
      const element = makeRootMeta(tag.name, tag);
      const wrapper = cascade(element, parents, tag.attrs.get('style') ?? '', new Map());
      const dimensions = wrapper.dimensions!;
      if (/^(none|contents|inline|inline-block|inline-flex|inline-grid)$/i.test(dimensions.get('display')?.value ?? '')) continue;
      const opacity = dimensions.get('opacity')?.value;
      if (/^(hidden|collapse)$/i.test(dimensions.get('visibility')?.value ?? '')
        || (opacity !== undefined && (page.a ? Number(opacity) < 1 : Number(opacity) === 0))) continue;
      if (['width', 'max-width', 'inline-size', 'max-inline-size'].some(property => {
        const value = dimensions.get(property)?.value;
        const fixed = value?.match(/^([\d.]+)(px|%|vw)$/i);
        return fixed && Number(fixed[1]) < (fixed[2] === 'px' ? width * .8 : 80);
      })) continue;
      if (page.a && height && ['height', 'max-height', 'block-size', 'max-block-size'].some(property => {
        const fixed = dimensions.get(property)?.value.match(/^([\d.]+)(px|%|vh)$/i);
        return fixed && Number(fixed[1]) <= (fixed[2] === 'px' ? height / 2 : 50);
      })) continue;
      const lookup = rootVariables(wrapper, inherited);
      const paint = resolvedBackground(wrapper, lookup);
      const visible = paint.a ? paint : wrapperPaint(content, [element, ...parents], lookup);
      if (page.a && visible.a !== 1) continue;
      if (visible.a >= .5) return visible;
      if (visible.a) best = visible;
    }
    return best;
  }
  const surface = compositeOver(wrapperPaint(content, [bodyEl, htmlEl], bodyLookup), page);
  if (surface.a) {
    if (surface.a < .5) return undefined;
    return backgroundTheme(srgbLuminance(surface.r, surface.g, surface.b), colors, extra) === 'dark' ? 'dark' : undefined;
  }
  return (body.scheme?.value ?? root.scheme?.value ?? metaScheme) === 'dark' ? 'dark' : undefined;
}

/** Unified theme resolution shared by inline embeds, Connect, and Studio:
 *  explicit card/global/placement overrides win first, then explicit authored `data-theme`, then computed/inferred theme. */
export function resolveBoardTheme(options: {
  html: string;
  cardTheme?: BoardTheme;
  globalTheme?: BoardTheme;
  placementTheme?: BoardTheme;
  computedTheme?: BoardTheme;
  fallback?: BoardTheme;
}): BoardTheme | undefined {
  if (options.cardTheme) return options.cardTheme;
  if (options.globalTheme) return options.globalTheme;
  if (options.placementTheme) return options.placementTheme;
  const explicit = explicitAuthoredTheme(options.html);
  if (explicit) return explicit;
  return options.computedTheme ?? inferBoardTheme(options.html) ?? options.fallback;
}

/** Characters that can change how HTML around a CSS run tokenizes (tags, attribute quotes, character references). */
const MARKUP_SIGNIFICANT = /[<>&"']/;

/** Rewrites `(prefers-color-scheme: dark|light)` features inside `@media` preludes (skipping CSS comments and strings)
 *  into reversible markers so both Chromium and WebKit match the chosen Preview theme regardless of OS preference.
 *  Each replaced span and its replacement hold no {@link MARKUP_SIGNIFICANT} character, so running this over text that
 *  the HTML parser reads differently (foreign-content `<style>`) cannot add, remove or move markup. */
export function rewritePrefersColorSchemeCss(css: string, nextTheme: BoardTheme): string {
  if (!/prefers-color-scheme|pc-pcs:/i.test(css)) return css;
  const spacing = String.raw`(?:\s|\/\*(?:[^*]|\*(?!\/))*\*\/)*`;
  const schemeFeature = new RegExp(String.raw`^\(${spacing}prefers-color-scheme${spacing}:${spacing}(dark|light)${spacing}\)`, 'i');
  let out = '', i = 0;
  const len = css.length;
  const replacePrelude = (prelude: string): string => {
    let res = '', j = 0, q = '';
    while (j < prelude.length) {
      const ch = prelude[j];
      if (q) {
        res += ch;
        if (ch === '\\' && j + 1 < prelude.length) res += prelude[++j];
        else if (ch === q) q = '';
        j++;
        continue;
      }
      if (ch === '"' || ch === "'") { q = ch; res += ch; j++; continue; }
      if (ch === '\\') { res += prelude.slice(j, j + 2); j += 2; continue; }
      const marked = /^\/\*pc-pcs:(dark|light)\*\/\(\s*(?:min|max)-width\s*:\s*0px\s*\)/i.exec(prelude.slice(j));
      if (marked) {
        const wanted = marked[1].toLowerCase() as BoardTheme;
        res += `/*pc-pcs:${wanted}*/(${wanted === nextTheme ? 'min' : 'max'}-width: 0px)`;
        j += marked[0].length;
        continue;
      }
      if (ch === '/' && prelude[j + 1] === '*') {
        const end = prelude.indexOf('*/', j + 2);
        if (end < 0) { res += prelude.slice(j); break; }
        res += prelude.slice(j, end + 2);
        j = end + 2;
        continue;
      }
      const feature = ch === '(' && schemeFeature.exec(prelude.slice(j));
      // A replaced span may only hold CSS: never markup-significant characters (a comment such as
      // `/*</svg>*/` inside the feature), so the rewrite cannot change how the HTML around it parses.
      if (feature && !MARKUP_SIGNIFICANT.test(feature[0])) {
        const wanted = feature[1].toLowerCase() as BoardTheme;
        res += `/*pc-pcs:${wanted}*/(${wanted === nextTheme ? 'min' : 'max'}-width: 0px)`;
        j += feature[0].length;
        continue;
      }
      res += ch;
      j++;
    }
    return res;
  };
  let quote = '';
  while (i < len) {
    const ch = css[i];
    if (quote) {
      out += ch;
      if (ch === '\\' && i + 1 < len) out += css[++i];
      else if (ch === quote) quote = '';
      i++;
      continue;
    }
    if (ch === '"' || ch === "'") { quote = ch; out += ch; i++; continue; }
    if (ch === '\\') { out += css.slice(i, i + 2); i += 2; continue; }
    if (ch === '/' && css[i + 1] === '*') {
      const end = css.indexOf('*/', i + 2);
      if (end < 0) { out += css.slice(i); break; }
      out += css.slice(i, end + 2);
      i = end + 2;
      continue;
    }
    if (ch === '@' && /^@media(?=[\s(])/i.test(css.slice(i))) {
      let end = i + 6, pq = '';
      while (end < len) {
        const c = css[end];
        if (pq) { if (c === '\\') end++; else if (c === pq) pq = ''; }
        else if (c === '\\') end++;
        else if (c === '"' || c === "'") pq = c;
        else if (c === '/' && css[end + 1] === '*') {
          const ce = css.indexOf('*/', end + 2);
          if (ce < 0) { end = len; break; }
          end = ce + 1;
        } else if (c === '{' || c === ';') break;
        end++;
      }
      out += css.slice(i, i + 6) + replacePrelude(css.slice(i + 6, end));
      i = end;
      continue;
    }
    out += ch;
    i++;
  }
  return out;
}

const previewColorSchemeRule = (theme: BoardTheme): string =>
  `:root{color-scheme:${theme}!important;}:where(input,select,textarea,button){color-scheme:${theme}!important;}\n`;

/** Applies the preview `color-scheme` meta + `:root` rule and rewrites author `@media (prefers-color-scheme: …)`
 *  blocks in an already-injected artboard document so Dark/Light preview works identically in Chromium and WebKit. */
export function applyPreviewColorScheme(docHtml: string, nextTheme: BoardTheme): string {
  const safeTheme: BoardTheme = nextTheme === 'dark' ? 'dark' : 'light';
  const tokenMarker = '<style data-pandacode-tokens>';
  const idx = docHtml.indexOf(tokenMarker);
  let result = docHtml;
  if (idx >= 0) {
    const meta = `<meta data-pandacode-color-scheme name="color-scheme" content="${safeTheme}">`;
    const headPart = docHtml.slice(0, idx) + meta + tokenMarker + previewColorSchemeRule(safeTheme);
    const rest = docHtml.slice(idx + tokenMarker.length);
    const tokensEnd = rest.indexOf('</style>');
    if (tokensEnd >= 0) {
      const afterTokens = rest.slice(tokensEnd + 8);
      result = headPart + rest.slice(0, tokensEnd + 8) + rewriteStyleTags(afterTokens, safeTheme);
    } else {
      result = headPart + rest;
    }
  }
  return result;
}

/** Update an already-loaded scriptless frame without reloading its document or losing its scroll position. */
export function syncBoardFrameTheme(frame: HTMLIFrameElement, theme: BoardTheme, tokensCss?: string): boolean {
  const doc = frame.contentDocument;
  const root = doc && safeDocumentElement(doc), body = doc && safeDocumentBody(doc);
  const tokens = safeQuerySelector(doc, 'style[data-pandacode-tokens]');
  if (!doc || !root || !tokens) return false;
  const scheme = previewColorSchemeRule(theme);
  const oldTokens = safeNodeTextContent(tokens);
  const newTokens = scheme + (tokensCss ?? oldTokens.replace(/^:root(?:\[data-theme\])?\{color-scheme:[^\n]*\n/, ''));
  if (newTokens !== oldTokens) setSafeNodeTextContent(tokens, newTokens);
  const meta = safeQuerySelector(doc, 'meta[data-pandacode-color-scheme]');
  if (meta) Element.prototype.setAttribute.call(meta, 'content', theme);
  for (const style of safeQuerySelectorAll(doc, 'style:not([data-pandacode-tokens])')) {
    const source = safeNodeTextContent(style);
    if (/prefers-color-scheme|pc-pcs:/i.test(source)) {
      const updated = rewritePrefersColorSchemeCss(source, theme);
      if (updated !== source) setSafeNodeTextContent(style, updated);
    }
  }
  Element.prototype.setAttribute.call(root, 'data-theme', theme);
  if (body && safeElementHasAttribute(body, 'data-theme')) Element.prototype.setAttribute.call(body, 'data-theme', theme);
  frame.dataset.previewTheme = theme;
  return true;
}

/** Shared by cards and Studio. The body's paint sits over the root and the artboard's paper. */
export function computedBoardTheme(doc: Document, colors?: DesignTokens['colors'], extra?: DesignTokens['extra']): BoardTheme | undefined {
  const view = safeDefaultView(doc), body = safeDocumentBody(doc), root = safeDocumentElement(doc);
  if (!view || !body || !root) return undefined;
  const styleOf = (node: Element): CSSStyleDeclaration => window.getComputedStyle.call(view, node);
  const color = (value: string): CssColor => {
    const parsed = parseCssColor(value);
    if (parsed) return parsed;
    const rgba = resolveCssColor(value);
    if (!rgba) return TRANSPARENT;
    const [r, g, b, a] = rgba;
    return { r: r / 255, g: g / 255, b: b / 255, a };
  };
  const bodyColor = color(styleOf(body).backgroundColor), rootColor = color(styleOf(root).backgroundColor);
  const backdrop = compositeOver(bodyColor, rootColor);
  let surface = backdrop;
  const width = safeElementMetric(root, 'clientWidth'), height = view.innerHeight;
  if (width > 0 && height > 0) {
    const paintedPage = backdrop.a > 0;
    const bodyRect = Element.prototype.getBoundingClientRect.call(body);
    const bodyTop = Math.max(0, bodyRect.top);
    const bodyEnd = Math.min(height, Math.max(bodyRect.bottom, bodyRect.top + safeElementMetric(body, 'scrollHeight')));
    type Surface = { top: number; bottom: number; area: number; color: CssColor };
    const dark: Surface[] = [], light: Surface[] = [];
    let remaining = MAX_SURFACE_NODES;
    function visit(parent: Element, depth: number): void {
      const children = safeElementChildren(parent);
      for (let i = 0; i < Math.min(children.length, MAX_SURFACE_CHILDREN) && remaining > 0; i++) {
        const child = children[i];
        if (!Element.prototype.matches.call(child, 'main, section, article, div, [role="main"], #app, #root')) continue;
        remaining--;
        const style = styleOf(child);
        if (style.visibility !== 'visible' || Number(style.opacity) === 0) continue;
        if (style.display === 'contents') {
          if (depth < MAX_TRANSPARENT_DEPTH) visit(child, depth + 1);
          continue;
        }
        const rect = Element.prototype.getBoundingClientRect.call(child);
        const visibleWidth = Math.min(rect.right, width) - Math.max(0, rect.left);
        const top = paintedPage ? Math.max(bodyTop, rect.top) : rect.top;
        const bottom = paintedPage ? Math.min(bodyEnd, rect.bottom) : rect.bottom;
        if (visibleWidth < width * .8 || bottom <= top) continue;
        const paint = color(style.backgroundColor);
        if (!paint.a) {
          if (depth < MAX_TRANSPARENT_DEPTH) visit(child, depth + 1);
          continue;
        }
        const combined = compositeOver(paint, backdrop);
        const paper = compositeOver(combined, PAPER);
        const group = srgbLuminance(paper.r, paper.g, paper.b) < .5 ? dark : light;
        group.push({ top, bottom, area: visibleWidth * (bottom - top), color: combined });
      }
    }
    visit(body, 0);
    function coverage(group: Surface[]): { span: number; largest?: Surface } {
      let span = 0, end = -Infinity, largest: Surface | undefined;
      for (const candidate of group.sort((a, b) => a.top - b.top)) {
        span += Math.max(0, candidate.bottom - Math.max(candidate.top, end));
        end = Math.max(end, candidate.bottom);
        if (!largest || candidate.area > largest.area) largest = candidate;
      }
      return { span, largest };
    }
    const darkCoverage = coverage(dark), lightCoverage = coverage(light);
    const { span: darkSpan, largest: largestDark } = darkCoverage;
    const { span: lightSpan, largest: largestLight } = lightCoverage;
    if (paintedPage) {
      const half = (bodyEnd - bodyTop) / 2;
      if (largestDark && darkSpan > half && darkSpan >= lightSpan) surface = largestDark.color;
      else if (largestLight && lightSpan > half) surface = largestLight.color;
    } else {
      const darkWins = darkSpan > lightSpan || (darkSpan === lightSpan && (largestDark?.area ?? 0) >= (largestLight?.area ?? 0));
      surface = (darkWins ? largestDark : largestLight)?.color ?? backdrop;
    }
  }
  // An unpainted board follows its authored color scheme.
  if (!surface.a) return undefined;
  const paper = compositeOver(surface, PAPER);
  return backgroundTheme(srgbLuminance(paper.r, paper.g, paper.b), colors, extra);
}

/** Elements whose content the HTML tokenizer does not read as markup (or, for `noscript`/`template`, that are skipped
 *  conservatively): their bodies are passed over whole. */
const OPAQUE_ELEMENTS = new Set(['script', 'title', 'textarea', 'template', 'noscript', 'xmp', 'noembed', 'noframes', 'iframe']);
/** The markup-significant characters of a string, in order: equal signatures mean no tag, quote or reference moved. */
const markupSignature = (text: string): string => text.replace(/[^<>&"']/g, '');
/** Index of the `</name` that closes a raw-text element (followed by `>`, `/` or whitespace), or -1. */
function rawTextClose(lower: string, name: string, from: number): number {
  const closingTag = `</${name}`;
  for (let close = lower.indexOf(closingTag, from); close >= 0; close = lower.indexOf(closingTag, close + closingTag.length)) {
    const boundary = lower[close + closingTag.length];
    if (boundary === '>' || boundary === '/' || isSpace(boundary)) return close;
  }
  return -1;
}
/** The HTML tag name at `from` (just after `<` or `</`): everything up to whitespace, `/` or `>`, lowercased. */
function htmlTagName(lower: string, from: number): string {
  let i = from;
  while (i < lower.length && lower[i] !== '>' && lower[i] !== '/' && !isSpace(lower[i])) i++;
  return lower.slice(from, i);
}

/** Rewrites `prefers-color-scheme` only inside the bodies of real `<style>` elements, found by one tokenizer pass over
 *  the already-sanitized document (comments, bogus comments, attribute quotes and raw-text elements respected, and a
 *  tag named exactly `style`, never `<style-x>` or `<stylex>`). Markup outside those bodies is copied byte for byte. A
 *  body that holds tag-like `<` (markup if the element sits in SVG or MathML, where `<style>` is not raw text) is left
 *  alone, and every rewritten body must keep its markup signature, so the rewrite can never change element structure. */
function rewriteStyleTags(html: string, nextTheme: BoardTheme): string {
  if (!/prefers-color-scheme|pc-pcs:/i.test(html)) return html;
  const lower = html.toLowerCase();
  let out = '', copied = 0;
  for (let at = html.indexOf('<'); at >= 0 && at < html.length;) {
    const next = html[at + 1] ?? '';
    if (html.startsWith('<!--', at)) {
      // `<!-->` and `<!--->` are complete comments; `--!>` also closes one.
      const dash = html.indexOf('-->', at + 2), bang = html.indexOf('--!>', at + 2);
      const close = dash < 0 ? bang : bang < 0 ? dash : Math.min(dash, bang);
      if (close < 0) break;
      at = html.indexOf('<', close + (close === bang ? 4 : 3));
      continue;
    }
    if (next === '!' || next === '?' || (next === '/' && !/[a-z]/i.test(html[at + 2] ?? ''))) {
      // Bogus comment (`<!x>`, `<?x>`, `</ x>`) ends at the first `>`.
      const close = html.indexOf('>', at + 1);
      if (close < 0) break;
      at = html.indexOf('<', close + 1);
      continue;
    }
    if (!/[a-z]/i.test(next) && next !== '/') { at = html.indexOf('<', at + 1); continue; }
    const { end } = scanTag(html, at);
    if (end < 0) break;
    if (next === '/') { at = html.indexOf('<', end); continue; }
    const name = htmlTagName(lower, at + 1);
    if (name === 'plaintext') break;
    if (name !== 'style' && !OPAQUE_ELEMENTS.has(name)) { at = html.indexOf('<', end); continue; }
    const close = rawTextClose(lower, name, end);
    if (name === 'style') {
      const body = html.slice(end, close < 0 ? html.length : close);
      if (/prefers-color-scheme|pc-pcs:/i.test(body) && !/<[a-z!/?]/i.test(body)) {
        const updated = rewritePrefersColorSchemeCss(body, nextTheme);
        if (updated !== body && markupSignature(updated) === markupSignature(body)) {
          out += html.slice(copied, end) + updated;
          copied = end + body.length;
        }
      }
    }
    if (close < 0) break;
    const closing = scanTag(html, close);
    if (closing.end < 0) break;
    at = html.indexOf('<', closing.end);
  }
  return copied === 0 ? html : out + html.slice(copied);
}
