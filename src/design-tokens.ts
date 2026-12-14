import { hasHiddenText, type BoardTheme, type DesignAudit, type DesignTokens } from './design-studio-types.ts';

/** A token value `tokens.css` may declare, as native `safe_css_value`: bounded, balanced, no declaration breakers, no
 *  resource loaders, and no hidden or control character (a single-line field, so no tab or line break either). */
export function safeCssValue(value: unknown): value is string {
  if (typeof value !== 'string' || !value || new TextEncoder().encode(value).length > 2048) return false;
  if (hasLoneSurrogate(value) || hasHiddenText(value, false) || /[;{}<>\\]/.test(value)) return false;
  // CSS fragments that load resources or break out of the declaration (tests/design-bench.test.mjs reads this list).
  return !['url(', 'image-set(', '-webkit-image-set(', 'image(', 'element(', 'src(', 'cross-fade(', '@import', 'expression(', '/*', '*/'].some(s => value.toLowerCase().includes(s)) && cssValueIsBalanced(value);
}

/** Sample document tokens; these colors belong to the artboards, never app chrome. */
export const DEFAULT_TOKENS: DesignTokens = {
  name: 'Studio foundations', version: 1,
  fonts: { display: 'Georgia, serif', body: 'system-ui, sans-serif', mono: 'ui-monospace, monospace' },
  colors: {
    light: { bg: '#faf9f6', surface: '#ffffff', surfaceRaised: '#f2f1ec', border: '#dedfd8', text: '#202420', textMuted: '#5b625b', accent: '#24634d', onAccent: '#ffffff', success: '#237345', warning: '#805c12', danger: '#b03535' },
    dark: { bg: '#171c19', surface: '#222a25', surfaceRaised: '#2d3831', border: '#3c4940', text: '#f2f3ed', textMuted: '#b1bdb3', accent: '#a5d8bb', onAccent: '#17281f', success: '#86d6a1', warning: '#edc878', danger: '#f29b9b' },
  },
  typeScale: { xs: '12px', sm: '14px', base: '16px', md: '18px', lg: '24px', xl: '48px', '2xl': '72px' },
  space: Object.fromEntries(Array.from({ length: 10 }, (_, i) => [String(i + 1), `${(i + 1) * 4}px`])),
  radius: { sm: '6px', md: '12px', lg: '20px', full: '999px' },
  shadow: { card: '0 2px 12px rgb(0 0 0 / 0.06)', raised: '0 8px 28px rgb(0 0 0 / 0.12)' },
};

/** Mirrors Rust token_key: numeric steps and semantic camelCase share one spelling. */
export function tokenKey(key: string): string {
  const source = key.replace(/^-+/, '');
  let out = '';
  for (let i = 0; i < source.length; i++) {
    const c = source[i];
    if (/[A-Z]/.test(c)) {
      const previousLower = i > 0 && /[a-z0-9]/.test(source[i - 1]);
      const acronymEnd = i > 0 && /[A-Z]/.test(source[i - 1]) && i + 1 < source.length && /[a-z]/.test(source[i + 1]);
      if ((previousLower || acronymEnd) && !out.endsWith('-')) out += '-';
      out += c.toLowerCase();
    } else if (/[a-z0-9-]/.test(c)) out += c;
    else if (/[_. ]/.test(c)) out += '-';
  }
  return out;
}

/** Same declaration order, normalized names and serialization as Rust compile_tokens. */
function cssValueIsBalanced(value: string): boolean {
  let quote: '"' | "'" | null = null;
  let escaped = false;
  const stack: string[] = [];
  for (let i = 0; i < value.length; i++) {
    const ch = value[i];
    if (escaped) { escaped = false; continue; }
    if (ch === '\\') { escaped = true; continue; }
    if (quote) {
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") { quote = ch; continue; }
    if (ch === '(') { stack.push(')'); continue; }
    if (ch === '[') { stack.push(']'); continue; }
    if (ch === ')' || ch === ']') {
      if (stack.pop() !== ch) return false;
    }
  }
  return !escaped && quote === null && stack.length === 0;
}

export function hasLoneSurrogate(value: string): boolean {
  return /[\uD800-\uDFFF]/u.test(value);
}

/** Match the native token schema while preserving the open token maps. */
export function canonicalizeDesignTokens(tokens: DesignTokens): DesignTokens {
  const object = (value: unknown) => value !== null && typeof value === 'object' && !Array.isArray(value);
  if (!object(tokens) || !object(tokens.fonts) || !object(tokens.colors) || !object(tokens.colors.light) || !object(tokens.colors.dark)
    || !object(tokens.typeScale) || !object(tokens.space) || !object(tokens.radius) || !object(tokens.shadow) || (tokens.extra !== undefined && !object(tokens.extra))) {
    throw new Error('Design tokens and token categories must be objects.');
  }
  const { name, version, fonts, colors: { light, dark }, typeScale, space, radius, shadow, extra } = tokens;
  const canonical: DesignTokens = { name, version, fonts, colors: { light, dark }, typeScale, space, radius, shadow };
  if (extra && Object.keys(extra).length > 0) canonical.extra = extra;
  return canonical;
}

export function compileTokensCss(tokens: DesignTokens): string {
  tokens = canonicalizeDesignTokens(tokens);
  const bytes = (value: string) => new TextEncoder().encode(value).length;
  if (typeof tokens.name !== 'string' || !tokens.name.trim() || hasLoneSurrogate(tokens.name) || hasHiddenText(tokens.name, false)
    || bytes(tokens.name) > 200 || !Number.isInteger(tokens.version) || tokens.version < 1 || tokens.version > 0xffffffff) throw new Error('Design tokens need a name and positive version.');
  if (!['display', 'body', 'mono'].every(k => k in tokens.fonts)) throw new Error('Fonts must define display, body and mono.');
  const declarations = (prefix: string, entries: Record<string, string>, seen: Set<string>) => {
    if (Object.keys(entries).length > 256) throw new Error('A token category holds at most 256 entries.');
    return Object.keys(entries).sort().map(key => {
      const name = prefix ? tokenKey(key) : key, value = entries[key];
      const valid = prefix ? name.length > 0 && name.length <= 100 && /^[A-Za-z0-9_. -]+$/.test(key) : /^[A-Za-z0-9_-]{1,64}$/.test(key);
      if (!valid || seen.has(prefix + name)) throw new Error('Token names must be unique CSS identifiers.');
      seen.add(prefix + name);
      if (!safeCssValue(value)) throw new Error(`Unsafe CSS value for token ${key}.`);
      return `  --${prefix}${name}: ${value};\n`;
    }).join('');
  };
  if (bytes(JSON.stringify(tokens, null, 2) + '\n') > 256 * 1024) throw new Error('Design tokens are too large.');
  const extraEntries = Object.entries(tokens.extra ?? {});
  if (extraEntries.length > 256) throw new Error('A token category holds at most 256 entries.');
  const rootNames = new Set<string>(), darkNames = new Set<string>();
  const foundations = declarations('font-', tokens.fonts, rootNames) + declarations('text-', tokens.typeScale, rootNames)
    + declarations('space-', tokens.space, rootNames) + declarations('radius-', tokens.radius, rootNames) + declarations('shadow-', tokens.shadow, rootNames);
  const light = declarations('color-', tokens.colors.light, rootNames);
  const dark = declarations('color-', tokens.colors.dark, darkNames);
  const lightExtra = declarations('', Object.fromEntries(extraEntries.filter(([key]) => !key.startsWith('dark.'))), rootNames);
  const darkExtra = declarations('', Object.fromEntries(extraEntries.filter(([key]) => key.startsWith('dark.')).map(([key, value]) => [key.slice(5), value])), darkNames);
  const css = ':root {\n' + foundations + lightExtra + light + '}\n' + `[data-theme="light"] {\n${light}}\n[data-theme="dark"] {\n${dark}${darkExtra}}\n`;
  if (bytes(css) > 256 * 1024) throw new Error('Design tokens are too large.');
  return css;
}

/** Preserve authored artboard colors, including after a live token refresh. */
export function designSystemStyle(tokensCss: string): string {
  return tokensCss + '\nhtml, body { forced-color-adjust: none; }\n';
}

const OFFLINE_POLICY = '<meta data-pandacode-policy http-equiv="Content-Security-Policy" content="default-src \'none\'; style-src \'unsafe-inline\'; img-src data:; font-src data:; connect-src \'none\'; script-src \'none\'; object-src \'none\'; frame-src \'none\'; base-uri \'none\'; form-action \'none\'">';
const URL_ATTRIBUTES = new Set('src srcset href action formaction poster data ping background srcdoc cite longdesc usemap manifest profile lowsrc dynsrc codebase archive classid icon imagesrcset imagesizes attributionSrc xml:base'.toLowerCase().split(' '));
const CSS_ATTRIBUTES = new Set('style fill stroke filter clip-path mask mask-image cursor marker marker-start marker-mid marker-end background'.split(' '));
/** HTML tags whose legacy `background` attribute holds a URL rather than CSS presentation syntax, matching `design_screenshot/sanitize/mod.rs`. */
const HTML_BACKGROUND_URL_TAGS = new Set(['body', 'table', 'thead', 'tbody', 'tfoot', 'tr', 'td', 'th']);
function isCssAttribute(tag: string, local: string, decodedValue: string): boolean {
  if (!CSS_ATTRIBUTES.has(local)) return false;
  if (local !== 'background' || tag === 'svg') return true;
  if (HTML_BACKGROUND_URL_TAGS.has(tag)) return false;
  return /^\s*[A-Za-z_-]+\(/.test(decodedValue);
}
const CHARACTER_REFERENCE = /&[#a-z]/i;
const BLOCKED_ELEMENTS = new Set('script noscript iframe object embed applet base link frame frameset fencedframe portal animate animatemotion animatetransform set marquee'.split(' '));
/** Reserved marker attributes owned by Studio's injected `<meta>` / `<style>` preamble shells. */
const RESERVED_MARKER_ATTRS = ['data-pandacode-tokens', 'data-pandacode-policy', 'data-pandacode-viewport', 'data-pandacode-color-scheme'] as const;
/** HTML integration points (SVG foreignObject, desc and title, MathML annotation-xml and text elements): HTML content under one
 *  makes the parser ignore a `</svg>` or `</math>`, so the sanitizer's foreign-content count stops tracking the parse. */
const FOREIGN_INTEGRATION_POINTS = new Set(['foreignobject', 'desc', 'title', 'annotation-xml', 'mi', 'mo', 'mn', 'ms', 'mtext']);
/** Open <svg>/<math> elements tracked before the rest of the document is simply treated as foreign (the stricter path). */
const FOREIGN_STACK_LIMIT = 256;
/** `name` values the Studio's reads of an artboard's `contentDocument` must not meet: Document's named properties
 *  override its built-ins, so `<form name="querySelector">` or `<img name="body">` would replace them. In a browser
 *  every member of Document (and its prototype chain) is checked too. */
const CLOBBERED_DOC_NAMES = new Set(['querySelector', 'querySelectorAll', 'body', 'head', 'documentElement', 'createElement', 'createTreeWalker', 'createRange', 'getElementById', 'getElementsByTagName', 'getElementsByClassName', 'getElementsByName', 'styleSheets', 'defaultView', 'activeElement', 'adoptedStyleSheets', 'location', 'domain', 'cookie', 'write', 'writeln', 'open', 'close', 'forms', 'images', 'links', 'scripts', 'all', 'children', 'firstElementChild', 'lastElementChild', 'fonts', 'readyState', 'contains', 'elementFromPoint', 'elementsFromPoint', 'ownerDocument', 'nodeType', 'constructor', 'toString', 'valueOf', 'hasOwnProperty', '__proto__']);
function clobbersDocument(value: string): boolean {
  return CLOBBERED_DOC_NAMES.has(value) || (typeof Document !== 'undefined' && value in Document.prototype);
}
/** Document also exposes an `<img>` (and `<image>`, which HTML5 parses as `<img>`) that has a name, and an `<object>`,
 *  by its `id`: `<img name="hero" id="querySelector">` clobbers `doc.querySelector` as surely as a name does. */
const DOCUMENT_ID_NAMED = new Set(['img', 'image', 'object']);
/** A form exposes its controls (and its images, including HTML5 `<image>`) by `name` and `id`, over its own and Element's members:
 *  `<form><input name="getAttribute"></form>` replaces `form.getAttribute`, `closest`, `tagName`… for every reader. */
const FORM_NAMED = new Set(['button', 'fieldset', 'input', 'object', 'output', 'select', 'textarea', 'img', 'image']);
/** Element, HTMLElement and HTMLFormElement members the Studio reads; in a browser their whole prototype chain is checked. */
const CLOBBERED_ELEMENT_NAMES = new Set(['getAttribute', 'hasAttribute', 'closest', 'style', 'tagName', 'localName', 'namespaceURI', 'nodeName', 'nodeType', 'getBoundingClientRect', 'getClientRects', 'offsetWidth', 'offsetHeight', 'clientWidth', 'clientHeight', 'clientLeft', 'clientTop', 'scrollWidth', 'scrollHeight', 'querySelector', 'querySelectorAll', 'parentElement', 'parentNode', 'children', 'childNodes', 'firstChild', 'classList', 'className', 'dataset', 'textContent', 'innerHTML', 'outerHTML', 'id', 'ownerDocument', 'elements', 'length', 'submit', 'reset', 'attributes', 'matches', 'contains', 'focus', 'blur', 'click', 'constructor', 'toString', 'valueOf', 'hasOwnProperty', '__proto__']);
function clobbersElement(value: string): boolean {
  return CLOBBERED_ELEMENT_NAMES.has(value) || (typeof HTMLFormElement !== 'undefined' && value in HTMLFormElement.prototype);
}
const NAMED_REFERENCES: Record<string, string> = { amp: '&', quot: '"', apos: "'", lt: '<', gt: '>' };
/** Decodes the character references the HTML parser resolves in an attribute value: decimal (`&#83;`) and hex
 *  (`&#x53;`) references, with or without their `;`, and `&amp;` `&quot;` `&apos;` `&lt;` `&gt;`. Any other named
 *  reference is left as written (callers either re-escape `&` or treat a leftover `&` as unsafe). */
export function decodeHtmlEntities(value: string): string {
  return value.replace(/&(?:#(\d+)|#[xX]([0-9a-fA-F]+)|(amp|quot|apos|lt|gt);)(;?)/g, (_whole, dec?: string, hex?: string, named?: string, semi?: string) => {
    if (named) return NAMED_REFERENCES[named] + (semi ?? '');
    // Leading zeros never change the code point; past eight digits it is out of range either way (as the parser reads it).
    const digits = (dec ?? hex!).replace(/^0+(?=.)/, '');
    const code = digits.length > 8 ? Infinity : Number.parseInt(digits, dec !== undefined ? 10 : 16);
    return !Number.isFinite(code) || code === 0 || code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff) ? '\ufffd' : String.fromCodePoint(code);
  });
}
/** A `name` or `id` attribute on `tag` that would shadow a member of the document or of an enclosing form. The value
 *  is checked as the parser reads it (`query&#83;elector` is `querySelector`); one keeping an undecoded `&` is dropped. */
function clobberingAttribute(tag: string, key: string, raw: string): boolean {
  const attr = key.toLowerCase();
  if (attr !== 'name' && attr !== 'id') return false;
  const value = decodeHtmlEntities(raw);
  if (value.includes('&')) return true;
  if ((attr === 'name' || DOCUMENT_ID_NAMED.has(tag)) && clobbersDocument(value)) return true;
  return FORM_NAMED.has(tag) && clobbersElement(value);
}
const RAW_TEXT = new Set(['script', 'noscript', 'iframe', 'style', 'textarea', 'title', 'xmp', 'noembed', 'noframes', 'plaintext']);
const HTML_ONLY_RAW_TEXT = new Set(['textarea', 'title', 'xmp', 'noembed', 'plaintext']);
type HtmlTag = {
  start: number; end: number; name: string; closing: boolean; selfClosing: boolean; foreign: boolean;
  attrs: Map<string, string | undefined>;
  raw?: { end: number; closeEnd: number };
};
type HtmlToken = HtmlTag | { start: number; end: number; name?: undefined; escape?: boolean };

const tagBoundary = (ch: string | undefined) => cssWhitespace(ch) || ch === '/' || ch === '>';
const attrBoundary = (ch: string | undefined) => tagBoundary(ch) || ch === '=' || ch === '<' || ch === '"' || ch === "'";

// All searches advance the same cursor, including failed candidates and raw content.
// Tracks open <svg>/<math> elements and integration points (matching native `ForeignScan` in
// `src-tauri/src/design_screenshot/sanitize/blocks.rs`), so foreign self-closing `<style />` and foreign
// `<title>`/`<textarea>`/`<xmp>`/`<noembed>`/`<plaintext>` do not enter HTML raw-text scanning.
function* htmlTokens(source: string): Generator<HtmlToken> {
  const length = source.length;
  let i = 0, stickyForeign = false, svgCount = 0, mathCount = 0;
  const foreignStack: ('svg' | 'math')[] = [];
  function readAttributes(attrs: HtmlTag['attrs'] | null) {
    let valid = true, selfClosing = false;
    while (i < length && source[i] !== '>') {
      const ch = source[i];
      if (cssWhitespace(ch) || ch === '/') {
        selfClosing = ch === '/';
        i++;
        continue;
      }
      selfClosing = false;
      if (attrBoundary(ch)) {
        valid = false;
        i++;
        continue;
      }
      const start = i++;
      while (i < length && !attrBoundary(source[i])) i++;
      const key = attrs ? source.slice(start, i).toLowerCase() : '';
      while (cssWhitespace(source[i])) i++;
      let value: string | undefined;
      if (source[i] === '=') {
        i++;
        while (cssWhitespace(source[i])) i++;
        const quote = source[i];
        if (quote === '"' || quote === "'") {
          const valueStart = ++i;
          while (i < length && source[i] !== quote) i++;
          if (attrs) value = source.slice(valueStart, i);
          if (i < length) i++;
        } else {
          const valueStart = i;
          while (i < length && !cssWhitespace(source[i]) && source[i] !== '>') i++;
          if (attrs) value = source.slice(valueStart, i);
        }
      }
      if (attrs && !attrs.has(key)) attrs.set(key, value);
    }
    const complete = i < length;
    if (complete) i++;
    return { complete, valid, selfClosing };
  }

  while (i < length) {
    if (source[i] !== '<') { i++; continue; }
    const start = i++;
    if (source.startsWith('!--', i)) {
      i += 3;
      while (i < length && !source.startsWith('-->', i) && !source.startsWith('--!>', i)) i++;
      if (i < length) i += source[i + 2] === '!' ? 4 : 3;
      yield { start, end: i };
      continue;
    }
    if (source[i] === '!') {
      while (i < length && source[i++] !== '>') { /* discard declaration */ }
      yield { start, end: i };
      continue;
    }
    const closing = source[i] === '/';
    if (!asciiLetter(source.charCodeAt(i + Number(closing)))) {
      yield { start, end: i, escape: true };
      continue;
    }
    if (closing) i++;
    const nameStart = i++;
    while (i < length && !attrBoundary(source[i])) i++;
    const name = source.slice(nameStart, i).toLowerCase();
    const attrs: HtmlTag['attrs'] = new Map();
    // HTML end tags ignore all attributes and trailing solidi; scan past them without recording any.
    const { complete, valid, selfClosing } = readAttributes(closing ? null : attrs);
    const end = i;
    const foreignBefore = stickyForeign || foreignStack.length > 0;
    let raw: HtmlTag['raw'];
    const scansRawText = complete && !closing && RAW_TEXT.has(name)
      && !(foreignBefore && ((name === 'style' && selfClosing) || HTML_ONLY_RAW_TEXT.has(name)));
    if (scansRawText) {
      let rawEnd = length;
      while (i < length) {
        if (name !== 'plaintext' && source.startsWith('</', i)) {
          const nameEnd = i + 2 + name.length;
          if (tagBoundary(source[nameEnd]) && source.slice(i + 2, nameEnd).toLowerCase() === name) {
            const closeStart = i;
            i = nameEnd;
            if (readAttributes(null).complete) rawEnd = closeStart;
            break;
          }
        }
        i++;
      }
      raw = { end: rawEnd, closeEnd: i };
    }
    if (complete && valid) {
      if (foreignStack.length > 0 && !closing && FOREIGN_INTEGRATION_POINTS.has(name)) stickyForeign = true;
      if (name === 'svg' || name === 'math') {
        if (!closing && !selfClosing) {
          // Nested past the limit: the rest of the document stays foreign, which only ever drops more.
          if (foreignStack.length >= FOREIGN_STACK_LIMIT) stickyForeign = true;
          else { foreignStack.push(name); if (name === 'svg') svgCount++; else mathCount++; }
        }
        // An end tag naming the innermost open foreign element closes it. One naming an element further out may not: a
        // breakout tag (`<math><div><svg>`) closes foreign elements this stack never sees, so the parser can reach HTML
        // content first and ignore the end tag while the inner <svg> stays open. That case can't be modelled from tokens
        // alone, so the rest of the document stays foreign, which only ever drops more. With none open, it is ignored.
        else if (closing && (name === 'svg' ? svgCount : mathCount) > 0) {
          if (foreignStack[foreignStack.length - 1] === name) { foreignStack.pop(); if (name === 'svg') svgCount--; else mathCount--; }
          else stickyForeign = true;
        }
      }
      yield { start, end, name, closing, selfClosing: closing ? false : selfClosing, foreign: stickyForeign || foreignStack.length > 0, attrs, raw };
    } else yield { start, end: i };
  }
}

function protoDescriptor(proto: object | null, prop: string): PropertyDescriptor | undefined {
  for (let p = proto; p; p = Object.getPrototypeOf(p)) {
    const desc = Object.getOwnPropertyDescriptor(p, prop);
    if (desc) return desc;
  }
  return undefined;
}

/** Prototype-safe DOM accessors so raw `<form>` elements with `<input name="style"|"children"|"textContent"|"getAttribute">` never clobber reads or edits. */
export function safeElementTagName(el: Element): string {
  return (protoDescriptor(Element.prototype, 'tagName')?.get?.call(el) as string | undefined) ?? '';
}
export function safeElementGetAttribute(el: Element, name: string): string | null {
  return Element.prototype.getAttribute.call(el, name);
}
export function safeElementHasAttribute(el: Element, name: string): boolean {
  return Element.prototype.hasAttribute.call(el, name);
}
export function safeElementChildren(el: Element): HTMLCollection {
  return protoDescriptor(Element.prototype, 'children')?.get?.call(el) as HTMLCollection;
}
export function safeParentElement(node: Node): HTMLElement | null {
  return (protoDescriptor(Node.prototype, 'parentElement')?.get?.call(node) as HTMLElement | null | undefined) ?? null;
}
export function safeOwnerDocument(node: Node): Document | null {
  return (protoDescriptor(Node.prototype, 'ownerDocument')?.get?.call(node) as Document | null | undefined) ?? null;
}
export function safeNodeTextContent(node: Node): string {
  return (protoDescriptor(Node.prototype, 'textContent')?.get?.call(node) as string | null | undefined) ?? '';
}
export function setSafeNodeTextContent(node: Node, value: string): void {
  protoDescriptor(Node.prototype, 'textContent')?.set?.call(node, value);
}
export function safeElementStyle(el: Element): CSSStyleDeclaration | null {
  try {
    const ns = protoDescriptor(Element.prototype, 'namespaceURI')?.get?.call(el) as string | null | undefined;
    const proto = ns === 'http://www.w3.org/2000/svg'
      ? (typeof SVGElement !== 'undefined' ? SVGElement.prototype : null)
      : ns === 'http://www.w3.org/1998/Math/MathML'
        ? (typeof MathMLElement !== 'undefined' ? MathMLElement.prototype : null)
        : (typeof HTMLElement !== 'undefined' ? HTMLElement.prototype : null);
    return (protoDescriptor(proto, 'style')?.get?.call(el) as CSSStyleDeclaration | undefined) ?? null;
  } catch { return null; }
}
export function safeDocumentBody(doc: Document): HTMLElement | null {
  const proto = typeof HTMLDocument !== 'undefined' ? HTMLDocument.prototype : Document.prototype;
  return (protoDescriptor(proto, 'body')?.get?.call(doc) as HTMLElement | null | undefined) ?? null;
}
export function safeDocumentElement(doc: Document): HTMLElement | null {
  return (protoDescriptor(Document.prototype, 'documentElement')?.get?.call(doc) as HTMLElement | null | undefined) ?? null;
}
export function safeDefaultView(doc: Document | null | undefined): Window | null {
  if (!doc) return null;
  return (protoDescriptor(Document.prototype, 'defaultView')?.get?.call(doc) as Window | null | undefined) ?? null;
}
export function safeElementMetric(el: Element | null | undefined, prop: 'scrollWidth' | 'clientWidth' | 'scrollHeight' | 'clientHeight'): number {
  if (!el) return 0;
  return (protoDescriptor(Element.prototype, prop)?.get?.call(el) as number | undefined) ?? 0;
}
export function safeQuerySelector<T extends Element = Element>(root: Document | Element | null | undefined, selector: string): T | null {
  if (!root || !selector) return null;
  try {
    const nodeType = protoDescriptor(Node.prototype, 'nodeType')?.get?.call(root) as number | undefined;
    const fn = nodeType === 9 ? Document.prototype.querySelector : Element.prototype.querySelector;
    return fn.call(root, selector) as T | null;
  } catch { return null; }
}
export function safeQuerySelectorAll<T extends Element = Element>(root: Document | Element | null | undefined, selector: string): T[] {
  if (!root || !selector) return [];
  try {
    const nodeType = protoDescriptor(Node.prototype, 'nodeType')?.get?.call(root) as number | undefined;
    const fn = nodeType === 9 ? Document.prototype.querySelectorAll : Element.prototype.querySelectorAll;
    return Array.from(fn.call(root, selector) as NodeListOf<T>);
  } catch { return []; }
}
export function escapeCssIdent(value: string): string {
  if (typeof CSS !== 'undefined' && typeof CSS.escape === 'function') return CSS.escape(value);
  return value.replace(/[^A-Za-z0-9_-]/g, ch => `\\${ch}`);
}

const LEADING_PROLOG = /^(?:\s|<!--[\s\S]*?-->|<![^>]*>|<\?[^>]*>)*/;
/** Edit the authored body inside a template, where resource elements remain inert. */
export function editArtboardSource(html: string, selector: string, change: (element: HTMLElement) => void): string | undefined {
  let start = 0, end = html.length, afterHead = 0, bodyTag = '';
  for (const token of htmlTokens(html)) {
    if (token.name === undefined || token.foreign) continue;
    const { name, closing } = token;
    if (name === 'body') {
      if (closing) { end = token.start; break; }
      if (!bodyTag) { start = token.end; bodyTag = html.slice(token.start, token.end); }
    } else if (name === 'head' && closing) {
      afterHead = token.end;
    } else if (name === 'html' && !closing && !afterHead) {
      afterHead = token.end;
    } else if (name === 'html' && closing) {
      end = token.start;
      break;
    }
  }

  if (!bodyTag) start = Math.min(afterHead, end);
  // A document with no <html>, <head> or <body> tag starts with its doctype and comments, which the template parser
  // would drop: keep that prefix byte-for-byte outside the edited fragment.
  if (!bodyTag && !afterHead) start = Math.min(LEADING_PROLOG.exec(html)?.[0].length ?? 0, end);
  const template = document.createElement('template');
  template.innerHTML = html.slice(start, end);
  const tag = document.createElement('template');
  tag.innerHTML = (bodyTag || '<body>').replace(/^<body/i, '<div') + '</div>';
  const wrapper = tag.content.firstElementChild as HTMLElement;
  wrapper.append(template.content);
  const bodySelector = /^body(?=$|[ >])/.test(selector);
  const element = selector === 'body' ? wrapper : safeQuerySelector<HTMLElement>(wrapper, bodySelector ? selector.replace(/^body/, ':scope') : selector);
  if (!element) return;
  change(element);
  if (element !== wrapper) return html.slice(0, start) + wrapper.innerHTML + html.slice(end);
  const updatedBody = wrapper.outerHTML.replace(/^<div/, '<body').replace(/<\/div>$/, '</body>');
  const tail = bodyTag ? html.slice(end).replace(/^<\/body\b[^>]*>/i, '') : html.slice(end);
  return html.slice(0, start - bodyTag.length) + updatedBody + tail;
}

const CSS_RESOURCE_FUNCTIONS = new Set(['url', 'image-set', '-webkit-image-set', 'image', 'element', '-moz-element', 'cross-fade', '-webkit-cross-fade', 'src']);
const BASE64_ALPHABET = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
/** Inline base64 rasters and web fonts a preview may keep: the same list as the host's `PREVIEW_DATA_TYPES`
 *  (design_screenshot/sanitize/mod.rs). SVG, HTML and anything percent-encoded stay blocked. */
const SAFE_DATA_PREFIXES = ['image/png', 'image/jpeg', 'image/jpg', 'image/gif', 'image/webp', 'image/avif', 'image/bmp', 'image/x-icon',
  'image/vnd.microsoft.icon', 'font/ttf', 'font/otf'].map(type => 'data:' + type + ';base64,');
const cssNewline = (ch: string | undefined) => ch === '\n' || ch === '\r' || ch === '\f';
const cssWhitespace = (ch: string | undefined) => ch === ' ' || ch === '\t' || cssNewline(ch);
const asciiLetter = (ch: number) => (ch >= 65 && ch <= 90) || (ch >= 97 && ch <= 122);
const asciiAlphanumeric = (ch: number) => asciiLetter(ch) || (ch >= 48 && ch <= 57);
/** CSS Syntax Level 3 "non-ASCII ident code point" over UTF-16 code units (a surrogate is part of a code point at or
 *  above U+10000, which is one), less U+FEFF (a BOM some engines strip). NBSP, U+2000–U+200B and the like are not: `\u00A0url(` is never read as an
 *  identifier running into `url(`. Narrower than a browser's older "any non-ASCII" rule, so it only ever sees more
 *  functions than the browser does, never fewer. */
const nonAsciiIdentifier = (ch: number) => ch === 0xb7 || (ch >= 0xc0 && ch <= 0xd6) || (ch >= 0xd8 && ch <= 0xf6)
  || (ch >= 0xf8 && ch <= 0x37d) || (ch >= 0x37f && ch <= 0x1fff) || ch === 0x200c || ch === 0x200d || ch === 0x203f || ch === 0x2040
  || (ch >= 0x2070 && ch <= 0x218f) || (ch >= 0x2c00 && ch <= 0x2fef) || (ch >= 0x3001 && ch <= 0xdfff)
  || (ch >= 0xf900 && ch <= 0xfdcf) || (ch >= 0xfdf0 && ch <= 0xfffd && ch !== 0xfeff);
const cssIdentifierChar = (ch: number) => asciiAlphanumeric(ch) || ch === 45 || ch === 95 || (ch >= 128 && nonAsciiIdentifier(ch));

/** Pixel limits use decoded dimensions, independently of the encoded artboard's byte limit. */
const MAX_IMAGE_PIXELS = 4_194_304;
const MAX_FONT_DECODED_BYTES = 128 * 1024, MAX_DOC_FONT_DECODED_BYTES = 256 * 1024;
/** One document's media and filter allowance (see FILTER_BLUR_MAX_PX for the filter half). */
export const previewImageBudget = () => ({
  remainingPixels: 16_777_216, remainingFontBytes: MAX_DOC_FONT_DECODED_BYTES,
  remainingFilters: MAX_FILTER_DECLARATIONS, remainingFilterPrimitives: MAX_FILTER_PRIMITIVES,
});
function imagePixels(width: number, height: number): number {
  const pixels = width * height;
  return width >= 1 && width <= 4096 && height >= 1 && height <= 4096 && pixels <= MAX_IMAGE_PIXELS ? pixels : 0;
}
const fourCC = (bytes: DataView, offset: number): string =>
  String.fromCharCode(bytes.getUint8(offset), bytes.getUint8(offset + 1), bytes.getUint8(offset + 2), bytes.getUint8(offset + 3));

const pngCrcTable = Uint32Array.from({ length: 256 }, (_, byte) => {
  for (let bit = 0; bit < 8; bit++) byte = (byte >>> 1) ^ (byte & 1 ? 0xedb88320 : 0);
  return byte >>> 0;
});
function pngPixels(bytes: DataView): number {
  const end = bytes.byteLength;
  if (end < 45 || bytes.getUint32(0) !== 0x89504e47 || bytes.getUint32(4) !== 0x0d0a1a0a
    || bytes.getUint32(8) !== 13 || fourCC(bytes, 12) !== 'IHDR') return 0;
  const pixels = imagePixels(bytes.getUint32(16), bytes.getUint32(20));
  if (!pixels || bytes.getUint8(26) !== 0 || bytes.getUint8(27) !== 0 || bytes.getUint8(28) > 1) return 0;
  const depth = bytes.getUint8(24), colorType = bytes.getUint8(25);
  if (!(colorType === 0 ? [1, 2, 4, 8, 16] : colorType === 3 ? [1, 2, 4, 8] : [2, 4, 6].includes(colorType) ? [8, 16] : []).includes(depth)) return 0;
  let imageBytes = 0;
  for (let offset = 8; offset + 12 <= end;) {
    const length = bytes.getUint32(offset), type = fourCC(bytes, offset + 4), dataEnd = offset + 8 + length;
    if (dataEnd + 4 > end || ['acTL', 'fcTL', 'fdAT'].includes(type) || (type === 'IHDR' && offset !== 8)) return 0;
    let crc = 0xffffffff;
    for (let i = offset + 4; i < dataEnd; i++) crc = (crc >>> 8) ^ pngCrcTable[(crc ^ bytes.getUint8(i)) & 255];
    if (((crc ^ 0xffffffff) >>> 0) !== bytes.getUint32(dataEnd)) return 0;
    if (type === 'IDAT') imageBytes += length;
    if (type === 'IEND') return !length && imageBytes && dataEnd + 4 === end ? pixels : 0;
    offset = dataEnd + 4;
  }
  return 0;
}

function jpegPixels(bytes: DataView): number {
  const end = bytes.byteLength;
  if (end < 4 || bytes.getUint16(0) !== 0xffd8) return 0;
  let pixels = 0, scanning = false, hasData = false;
  for (let offset = 2; offset < end;) {
    if (bytes.getUint8(offset++) !== 0xff) {
      if (!scanning) return 0;
      hasData = true;
      continue;
    }
    while (offset < end && bytes.getUint8(offset) === 0xff) offset++;
    if (offset === end) return 0;
    const marker = bytes.getUint8(offset++);
    if (scanning && marker === 0) { hasData = true; continue; }
    if (scanning && marker >= 0xd0 && marker <= 0xd7) continue;
    scanning = false;
    if (marker === 0xd9) return hasData && offset === end ? pixels : 0;
    if (marker === 0 || (marker >= 0xd0 && marker <= 0xd8) || marker === 0xdc || offset + 2 > end) return 0;
    const length = bytes.getUint16(offset);
    if (length < 2 || offset + length > end) return 0;
    if (marker >= 0xc0 && marker <= 0xcf && ![0xc4, 0xc8, 0xcc].includes(marker)) {
      if (pixels || length < 8) return 0;
      const components = bytes.getUint8(offset + 7);
      if (components < 1 || components > 4 || length !== 8 + 3 * components || ![8, 12, 16].includes(bytes.getUint8(offset + 2))) return 0;
      pixels = imagePixels(bytes.getUint16(offset + 5), bytes.getUint16(offset + 3));
      if (!pixels) return 0;
    }
    if (marker === 0xda) {
      if (!pixels || length < 8 || !bytes.getUint8(offset + 2) || length !== 6 + 2 * bytes.getUint8(offset + 2)) return 0;
      scanning = true;
    }
    offset += length;
  }
  return 0;
}

function gifPixels(bytes: DataView): number {
  const end = bytes.byteLength;
  if (end < 14 || fourCC(bytes, 0) !== 'GIF8' || ![0x3761, 0x3961].includes(bytes.getUint16(4))) return 0;
  const width = bytes.getUint16(6, true), height = bytes.getUint16(8, true), pixels = imagePixels(width, height);
  if (!pixels) return 0;
  const paletteBytes = (flags: number) => flags & 0x80 ? 3 << ((flags & 7) + 1) : 0;
  let frames = 0, offset = 13 + paletteBytes(bytes.getUint8(10));
  while (offset < end) {
    const block = bytes.getUint8(offset++);
    if (block === 0x3b) return frames === 1 && offset === end ? pixels : 0;
    if (block === 0x2c) {
      if (++frames > 1 || offset + 9 >= end) return 0;
      const left = bytes.getUint16(offset, true), top = bytes.getUint16(offset + 2, true);
      const w = bytes.getUint16(offset + 4, true), h = bytes.getUint16(offset + 6, true);
      if (!w || !h || left + w > width || top + h > height) return 0;
      offset += 9 + paletteBytes(bytes.getUint8(offset + 8));
      if (offset >= end || bytes.getUint8(offset) < 2 || bytes.getUint8(offset) > 8) return 0;
    } else if (block !== 0x21 || offset >= end) return 0;
    // Each extension or image has length-prefixed data sub-blocks and a zero terminator.
    // Match native raster.rs: an image frame must contain at least one non-empty LZW sub-block.
    offset++;
    if (block === 0x2c && (offset >= end || bytes.getUint8(offset) === 0)) return 0;
    while (offset < end && bytes.getUint8(offset)) offset += 1 + bytes.getUint8(offset);
    if (offset >= end) return 0;
    offset++;
  }
  return 0;
}

function webpPixels(bytes: DataView): number {
  const end = bytes.byteLength;
  if (end < 20 || fourCC(bytes, 0) !== 'RIFF' || bytes.getUint32(4, true) + 8 !== end || fourCC(bytes, 8) !== 'WEBP') return 0;
  let width = 0, height = 0, canvasWidth = 0, canvasHeight = 0, hasFrame = false, offset = 12;
  for (; offset + 8 <= end;) {
    const type = fourCC(bytes, offset), length = bytes.getUint32(offset + 4, true), start = offset + 8;
    const next = start + length + (length & 1);
    if (next > end || type === 'ANIM' || type === 'ANMF') return 0;
    if (type === 'VP8X') {
      if (offset !== 12 || length !== 10 || (bytes.getUint32(start) & 0xc3ffffff)) return 0;
      canvasWidth = (bytes.getUint32(start + 4, true) & 0xffffff) + 1;
      canvasHeight = (bytes.getUint32(start + 6, true) >>> 8) + 1;
      if (!imagePixels(canvasWidth, canvasHeight)) return 0;
    } else if (type === 'VP8 ') {
      if (hasFrame || length <= 10 || (bytes.getUint8(start) & 1)
        || (bytes.getUint32(start + 2) & 0xffffff) !== 0x9d012a) return 0;
      const partition = (bytes.getUint32(start, true) & 0xffffff) >>> 5;
      if (!partition || partition > length - 10) return 0;
      hasFrame = true;
      width = bytes.getUint16(start + 6, true) & 0x3fff;
      height = bytes.getUint16(start + 8, true) & 0x3fff;
    } else if (type === 'VP8L') {
      if (hasFrame || length <= 5 || bytes.getUint8(start) !== 0x2f) return 0;
      const info = bytes.getUint32(start + 1, true);
      if (info >>> 29) return 0;
      hasFrame = true;
      width = (info & 0x3fff) + 1;
      height = ((info >>> 14) & 0x3fff) + 1;
    }
    offset = next;
  }
  if (!hasFrame || offset !== end || (canvasWidth && (canvasWidth !== width || canvasHeight !== height))) return 0;
  return imagePixels(width, height);
}

/** BMP's DIB and the DIB variant of ICO, matching native `bitmap_header`/`bmp_dimensions`/`ico_pixels` in `raster.rs`. */
type BitmapHeader = {
  width: number; height: number; depth: number; compression: number; imageLen: number; dataStart: number;
};
function bitmapHeader(bytes: DataView): BitmapHeader | null {
  const end = bytes.byteLength;
  if (end < 12) return null;
  const headerLen = bytes.getUint32(0, true), core = headerLen === 12;
  if (headerLen > end || ![12, 40, 52, 56, 108, 124].includes(headerLen)) return null;
  const width = core ? bytes.getUint16(4, true) : bytes.getInt32(4, true);
  const height = core ? bytes.getUint16(6, true) : Math.abs(bytes.getInt32(8, true));
  const planes = bytes.getUint16(core ? 8 : 12, true);
  const depth = bytes.getUint16(core ? 10 : 14, true);
  const compression = core ? 0 : bytes.getUint32(16, true);
  const imageLen = core ? 0 : bytes.getUint32(20, true);
  const rawColors = core ? 0 : bytes.getUint32(32, true);
  const validCompression = compression === 0
    || (compression === 1 && depth === 8)
    || (compression === 2 && depth === 4)
    || ((compression === 3 || compression === 6) && (depth === 16 || depth === 32));
  if (width < 0 || planes !== 1 || ![1, 4, 8, 16, 24, 32].includes(depth) || !validCompression) return null;
  const colors = rawColors === 0 && depth <= 8 ? 1 << depth : rawColors;
  const maskLen = headerLen === 40 ? (compression === 3 ? 12 : compression === 6 ? 16 : 0) : 0;
  const dataStart = headerLen + maskLen + colors * (core ? 3 : 4);
  return { width, height, depth, compression, imageLen, dataStart };
}
const bitmapBytes = (width: number, height: number, depth: number): number => Math.ceil((width * depth) / 32) * 4 * height;
function bmpPixels(bytes: DataView): number {
  if (bytes.byteLength < 26 || bytes.getUint16(0) !== 0x424d || bytes.getUint32(2, true) !== bytes.byteLength) return 0;
  const dataStart = bytes.getUint32(10, true) - 14;
  const dib = new DataView(bytes.buffer, bytes.byteOffset + 14, bytes.byteLength - 14);
  const h = bitmapHeader(dib);
  if (!h) return 0;
  const pixels = imagePixels(h.width, h.height);
  if (!pixels || dataStart < h.dataStart || dataStart > dib.byteLength) return 0;
  const available = dib.byteLength - dataStart;
  const needed = h.compression === 1 || h.compression === 2 ? h.imageLen : bitmapBytes(h.width, h.height, h.depth);
  return needed > 0 && available >= needed ? pixels : 0;
}
function icoPixels(bytes: DataView): number {
  if (bytes.byteLength < 22 || bytes.getUint32(0) !== 0x00000100) return 0;
  const count = bytes.getUint16(4, true), directoryEnd = 6 + 16 * count;
  if (directoryEnd > bytes.byteLength) return 0;
  let total = 0;
  const entries: { start: number; length: number; width: number; height: number }[] = [];
  for (let offset = 6; offset < directoryEnd; offset += 16) {
    const width = bytes.getUint8(offset) || 256, height = bytes.getUint8(offset + 1) || 256;
    const length = bytes.getUint32(offset + 8, true), start = bytes.getUint32(offset + 12, true);
    if (!length || start < directoryEnd || start + length > bytes.byteLength) return 0;
    total += width * height;
    if (total > MAX_IMAGE_PIXELS) return 0;
    entries.push({ start, length, width, height });
  }
  // Check entry ranges before parsing their contents, so no bytes are parsed twice.
  let end = directoryEnd;
  for (const { start, length, width, height } of entries.sort((a, b) => a.start - b.start)) {
    if (start < end) return 0;
    end = start + length;
    const image = new DataView(bytes.buffer, bytes.byteOffset + start, length);
    if (length >= 24 && image.getUint32(0) === 0x89504e47) {
      if (image.getUint32(16) !== width || image.getUint32(20) !== height || !pngPixels(image)) return 0;
    } else {
      const h = bitmapHeader(image);
      const heightHalf = h ? h.height / 2 : 0;
      if (!h || h.height % 2 !== 0 || h.width !== width || heightHalf !== height
        || (h.compression !== 0 && h.compression !== 3 && h.compression !== 6)
        || h.dataStart > image.byteLength || image.byteLength - h.dataStart < bitmapBytes(h.width, heightHalf, h.depth)) return 0;
    }
  }
  return total;
}

type BoxHeader = { type: string; start: number; end: number };
/** Read ISO BMFF boxes only at their declared boundaries. The artboard data limit makes large-size boxes unnecessary. */
function boxes(bytes: DataView, start: number, end: number): BoxHeader[] | null {
  const result: BoxHeader[] = [];
  while (start + 8 <= end) {
    const length = bytes.getUint32(start), type = fourCC(bytes, start + 4);
    if (length < 8 || start + length > end || ['moov', 'mvex', 'trak'].includes(type)) return null;
    result.push({ type, start: start + 8, end: start + length });
    start += length;
  }
  return start === end ? result : null;
}

/** Bound the coded size as well as AVIF container dimensions, before a codec can allocate either image. */
function av1StillPixels(bytes: DataView, offset: number, end: number): number {
  let pixels = 0, frame = false;
  while (offset < end) {
    const header = bytes.getUint8(offset++), type = (header >> 3) & 15;
    if ((header & 0x81) || !(header & 2) || (header & 4)) return 0;
    let length = 0, shift = 0, part: number;
    do {
      if (offset >= end || shift > 21) return 0;
      part = bytes.getUint8(offset++);
      length += (part & 127) * 2 ** shift;
      shift += 7;
    } while (part & 128);
    if (offset + length > end) return 0;
    if (type === 1) {
      if (pixels || length < 3) return 0;
      let bit = 0;
      const readBits = (count: number) => {
        let result = 0;
        for (let i = 0; i < count; i++, bit++) result = (result << 1) | ((bytes.getUint8(offset + (bit >> 3)) >> (7 - (bit & 7))) & 1);
        return result;
      };
      if (readBits(3) > 2 || !readBits(1)) return 0;
      if (readBits(1)) readBits(5);
      else {
        // For still pictures accept one operating point with no timing or display-delay metadata.
        if (length < 5 || readBits(1) || readBits(1) || readBits(5)) return 0;
        readBits(12);
        if (readBits(5) > 7) readBits(1);
      }
      const widthBits = readBits(4) + 1, heightBits = readBits(4) + 1;
      if (bit + widthBits + heightBits > length * 8) return 0;
      pixels = imagePixels(readBits(widthBits) + 1, readBits(heightBits) + 1);
      if (!pixels) return 0;
    } else if (type === 3 || type === 6) {
      if (!pixels || frame || !length) return 0;
      frame = true;
    }
    offset += length;
  }
  return frame ? pixels : 0;
}

function avifPixels(bytes: DataView): number {
  const top = boxes(bytes, 0, bytes.byteLength), brand = top?.[0];
  if (brand?.type !== 'ftyp' || brand.end - brand.start < 8 || (brand.end - brand.start) % 4) return 0;
  let still = false;
  for (let i = brand.start; i < brand.end; i += 4) {
    if (i === brand.start + 4) continue; // minor version
    const type = fourCC(bytes, i);
    if (type === 'avis') return 0;
    if (type === 'avif') still = true;
  }
  const only = (list: BoxHeader[], type: string) => {
    const matches = list.filter(box => box.type === type);
    return matches.length === 1 ? matches[0] : undefined;
  };
  const meta = only(top!, 'meta');
  if (!still || !meta || meta.end - meta.start < 4 || bytes.getUint32(meta.start)) return 0;
  const contents = boxes(bytes, meta.start + 4, meta.end);
  if (!contents) return 0;
  const iprp = only(contents, 'iprp'), pitm = only(contents, 'pitm'), iloc = only(contents, 'iloc'), iinf = only(contents, 'iinf');
  if (!iprp || !pitm || !iloc || !iinf || pitm.end - pitm.start !== 6 || bytes.getUint32(pitm.start)) return 0;
  const props = boxes(bytes, iprp.start, iprp.end), ipco = props && only(props, 'ipco');
  const properties = ipco && boxes(bytes, ipco.start, ipco.end);
  if (!properties || !properties.some(box => box.type === 'av1C')) return 0;
  let declaredPixels = 0;
  for (const box of properties.filter(box => box.type === 'ispe')) {
    if (box.end - box.start !== 12 || bytes.getUint32(box.start)) return 0;
    const pixels = imagePixels(bytes.getUint32(box.start + 4), bytes.getUint32(box.start + 8));
    if (!pixels) return 0;
    declaredPixels += pixels;
  }
  if (!declaredPixels || declaredPixels > MAX_IMAGE_PIXELS) return 0;

  // A still preview accepts directly coded AV1 items (including alpha), and metadata. Derived images and
  // fragmented AV1 extents have independent allocation paths; omit them when their size cannot be verified here.
  if (iinf.end - iinf.start < 6 || bytes.getUint32(iinf.start)) return 0;
  const items = boxes(bytes, iinf.start + 6, iinf.end);
  if (!items || items.length !== bytes.getUint16(iinf.start + 4)) return 0;
  const coded = new Set<number>(), ids = new Set<number>();
  for (const box of items) {
    if (box.type !== 'infe' || box.end - box.start < 13 || bytes.getUint8(box.start) !== 2 || bytes.getUint16(box.start + 6)) return 0;
    const id = bytes.getUint16(box.start + 4), type = fourCC(bytes, box.start + 8);
    if (ids.has(id) || !['av01', 'Exif', 'mime'].includes(type)) return 0;
    ids.add(id);
    if (type === 'av01') coded.add(id);
  }
  if (!coded.has(bytes.getUint16(pitm.start + 4))) return 0;

  const idat = only(contents, 'idat'), media = only(top!, 'mdat');
  if (iloc.end - iloc.start < 8) return 0;
  const version = bytes.getUint8(iloc.start), sizes = bytes.getUint16(iloc.start + 4);
  const offsetSize = sizes >>> 12, lengthSize = (sizes >>> 8) & 15, baseSize = (sizes >>> 4) & 15;
  if (version > 1 || (sizes & 15) || ![offsetSize, lengthSize, baseSize].every(size => size <= 4)) return 0;
  let cursor = iloc.start + 8, codedPixels = 0, codedBytes = 0;
  const read = (size: number) => {
    if (cursor + size > iloc.end) throw new RangeError('Truncated AVIF item location');
    let value = 0;
    for (let i = 0; i < size; i++) value = value * 256 + bytes.getUint8(cursor++);
    return value;
  };
  const count = bytes.getUint16(iloc.start + 6);
  if (count !== ids.size) return 0;
  for (let i = 0; i < count; i++) {
    const id = read(2), method = version === 1 ? read(2) : 0, reference = read(2), base = read(baseSize), extents = read(2);
    if (!ids.delete(id) || reference || method > 1 || extents !== 1) return 0;
    const bounds = method === 1 ? idat : media;
    const offset = (method === 1 ? bounds?.start ?? 0 : 0) + base + read(offsetSize), length = read(lengthSize);
    if (!bounds || !length || offset < bounds.start || offset + length > bounds.end) return 0;
    if (coded.has(id)) {
      codedBytes += length;
      if (codedBytes > bytes.byteLength) return 0;
      const pixels = av1StillPixels(bytes, offset, offset + length);
      if (!pixels) return 0;
      codedPixels += pixels;
      if (codedPixels > MAX_IMAGE_PIXELS) return 0;
    }
  }
  return cursor === iloc.end ? Math.max(declaredPixels, codedPixels) : 0;
}

const rasterPixels: Readonly<Record<string, (bytes: DataView) => number>> = {
  'image/png': pngPixels, 'image/jpeg': jpegPixels, 'image/jpg': jpegPixels, 'image/gif': gifPixels,
  'image/webp': webpPixels, 'image/bmp': bmpPixels, 'image/x-icon': icoPixels,
  'image/vnd.microsoft.icon': icoPixels, 'image/avif': avifPixels,
};
const fontSignatures: Readonly<Record<string, number[]>> = {
  'font/ttf': [0x00010000, 0x74727565], 'font/otf': [0x4f54544f],
};

const alignFontTable = (length: number): number => Math.ceil(length / 4) * 4;
type FontRange = { start: number; end: number };

function disjointFontRanges(ranges: FontRange[]): boolean {
  ranges.sort((a, b) => a.start - b.start);
  return ranges.every((range, index) => index === 0 || ranges[index - 1].end <= range.start);
}

/** Checks the SFNT table directory before charging the font to the document's budget. */
function decodedFontBytes(type: string, bytes: DataView): number {
  const size = bytes.byteLength;
  if (size < 12 || size > MAX_FONT_DECODED_BYTES || !fontSignatures[type].includes(bytes.getUint32(0))) return 0;
  const tables = bytes.getUint16(4), directoryEnd = 12 + tables * 16;
  if (tables < 1 || tables > 64 || directoryEnd > size) return 0;
  const ranges: FontRange[] = [];
  let sfntSize = directoryEnd;
  for (let entry = 12; entry < directoryEnd; entry += 16) {
    const start = bytes.getUint32(entry + 8), length = bytes.getUint32(entry + 12), end = start + length;
    if (start < directoryEnd || !length || end > size) return 0;
    ranges.push({ start, end });
    sfntSize += alignFontTable(length);
  }
  return sfntSize <= MAX_FONT_DECODED_BYTES && disjointFontRanges(ranges) ? Math.max(sfntSize, size) : 0;
}

/** A URL an inert preview may load: a same-document fragment or an allowlisted base64 data URI. */
export function previewUrl(value: string, budget = previewImageBudget()): boolean {
  if (value[0] === '#') {
    for (let i = 1; i < value.length; i++) {
      if (!asciiAlphanumeric(value.charCodeAt(i)) && !'_.:-'.includes(value[i])) return false;
    }
    return true;
  }
  const prefix = SAFE_DATA_PREFIXES.find(candidate => value.slice(0, candidate.length).toLowerCase() === candidate);
  if (!prefix) return false;

  let end = value.length;
  if (value[end - 1] === '=') end--;
  if (value[end - 1] === '=') end--;
  if (end <= prefix.length) return false;
  for (let i = prefix.length; i < end; i++) {
    if (!asciiAlphanumeric(value.charCodeAt(i)) && value[i] !== '+' && value[i] !== '/') return false;
  }
  // atob ignores unused trailing bits that the native base64 decoder requires to be zero.
  const unusedBits = ((end - prefix.length) * 6) % 8;
  if (BASE64_ALPHABET.indexOf(value[end - 1]) & ((1 << unusedBits) - 1)) return false;
  const type = prefix.slice(5, -8);
  try {
    const binary = atob(value.slice(prefix.length));
    const bytes = new DataView(Uint8Array.from(binary, ch => ch.charCodeAt(0)).buffer);
    if (type.startsWith('font/')) {
      const fontBytes = decodedFontBytes(type, bytes);
      if (!fontBytes || fontBytes > budget.remainingFontBytes) return false;
      budget.remainingFontBytes -= fontBytes;
      return true;
    }
    const pixels = rasterPixels[type](bytes);
    if (!pixels || pixels > budget.remainingPixels) return false;
    budget.remainingPixels -= pixels;
    return true;
  } catch {
    // Malformed base64 or a binary header whose fields run past the end of the data.
    return false;
  }
}

/** Options for an inert preview document. `freezeMotion`: a still picture (thread miniatures), so every
 *  `@keyframes` block and `animation*`/`transition*` declaration is removed, whatever its specificity or `!important`. */
export type InertDocumentOptions = { freezeMotion?: boolean; viewportHeight?: number };

const VIEWPORT_HEIGHT_LENGTH = /([+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)(?:[sld]vh|vh)(?![\w-])/iy;

const KEYFRAMES_AT_RULE = /@(?:-[a-z]+-)?keyframes(?![\w-])/iy;
const MOTION_PROPERTY = /(?:-[a-z]+-)?(?:animation|transition)(?:-[a-z-]*)?\s*:/iy;
/** Advance past a CSS backslash escape (`\x` or `\HHHHHH `). */
function cssEscapeEnd(css: string, start: number): number {
  let i = start + 1;
  if (i >= css.length) return i;
  const hexEnd = cssHexEnd(css, i);
  if (hexEnd === i) return i + (css[i] === '\r' && css[i + 1] === '\n' ? 2 : 1);
  i = hexEnd;
  if (cssWhitespace(css[i])) i += css[i] === '\r' && css[i + 1] === '\n' ? 2 : 1;
  return i;
}
/** Drops keyframes rules (balanced braces) and motion declarations from decoded CSS, skipping CSS strings,
 *  comments and backslash escapes so string literals like `content: "@keyframes {"` or `content: "}"` never
 *  corrupt or truncate following styles. Every removal leaves a space so the text on either side can never
 *  glue into a new token (`ur@keyframes;l(` stays `ur l(`). `offlineCss` runs this before its resource and
 *  `<` scan, so nothing it emits escapes that scan. */
export function freezeCssMotion(css: string): string {
  const skipNonCode = (source: string, index: number): number => {
    if (source[index] === '"' || source[index] === "'") return cssStringEnd(source, index);
    if (source[index] === '/' && source[index + 1] === '*') {
      const end = source.indexOf('*/', index + 2);
      return end < 0 ? source.length : end + 2;
    }
    if (source[index] === '\\') return cssEscapeEnd(source, index);
    return -1;
  };
  let out = '';
  for (let i = 0; i < css.length;) {
    const skipped = skipNonCode(css, i);
    if (skipped >= 0) { out += css.slice(i, skipped); i = skipped; continue; }
    KEYFRAMES_AT_RULE.lastIndex = i;
    const at = css[i] === '@' ? KEYFRAMES_AT_RULE.exec(css) : null;
    if (!at) { out += css[i++]; continue; }
    i += at[0].length;
    while (i < css.length && css[i] !== '{' && css[i] !== ';') {
      const next = skipNonCode(css, i);
      i = next >= 0 ? next : i + 1;
    }
    if (css[i] === ';') { out += ' '; i++; continue; }
    let depth = 0;
    while (i < css.length) {
      const next = skipNonCode(css, i);
      if (next >= 0) { i = next; continue; }
      if (css[i] === '{') { depth++; i++; }
      else if (css[i] === '}') { i++; if (--depth === 0) break; }
      else i++;
    }
    out += ' ';
  }
  let result = '';
  for (let i = 0; i < out.length;) {
    const skipped = skipNonCode(out, i);
    if (skipped >= 0) { result += out.slice(i, skipped); i = skipped; continue; }
    const atBoundary = i === 0 || /[{;}\s]/.test(out[i - 1]) || (i >= 2 && out[i - 2] === '*' && out[i - 1] === '/');
    let prop: RegExpExecArray | null = null;
    if (atBoundary && (out[i] === '-' || out[i] === 'a' || out[i] === 'A' || out[i] === 't' || out[i] === 'T')) {
      MOTION_PROPERTY.lastIndex = i;
      prop = MOTION_PROPERTY.exec(out);
    }
    if (!prop) { result += out[i++]; continue; }
    i += prop[0].length;
    while (i < out.length && out[i] !== ';' && out[i] !== '{' && out[i] !== '}') {
      const next = skipNonCode(out, i);
      i = next >= 0 ? next : i + 1;
    }
    if (out[i] === ';') i++;
    result += ' ';
  }
  return result;
}

function cssHexEnd(css: string, start: number): number {
  let end = start;
  while (end - start < 6 && end < css.length && '0123456789abcdefABCDEF'.includes(css[end])) end++;
  return end;
}

/** A string includes escaped delimiters and continuations. A raw newline ends a bad string token. */
function cssStringEnd(css: string, start: number): number {
  const quote = css[start];
  let i = start + 1;
  while (i < css.length && !cssNewline(css[i])) {
    const ch = css[i++];
    if (ch === quote) break;
    if (ch !== '\\' || i === css.length) continue;
    const hexEnd = cssHexEnd(css, i);
    if (hexEnd === i) i += css[i] === '\r' && css[i + 1] === '\n' ? 2 : 1;
    else {
      i = hexEnd;
      if (cssWhitespace(css[i])) i += css[i] === '\r' && css[i + 1] === '\n' ? 2 : 1;
    }
  }
  return i;
}

/** Filter cost budget, matching native `limit_document_filters` in `sanitize/css_budget.rs` and `audit.mjs`. Boards render as
 *  same-process srcdoc frames, and nested `filter`/`backdrop-filter` layers or long SVG primitive chains can stall the
 *  app's paint for seconds. Blur radii (in `blur()` and `drop-shadow()`) are capped at FILTER_BLUR_MAX_PX, a document
 *  keeps its first MAX_FILTER_DECLARATIONS filter declarations (stylesheets, style attributes and `filter` presentation
 *  attributes, in document order) and its first MAX_FILTER_PRIMITIVES SVG `fe*` start tags; the rest are dropped. */
export const FILTER_BLUR_MAX_PX = 24, MAX_FILTER_DECLARATIONS = 32, MAX_FILTER_PRIMITIVES = 16;
const FILTER_PROPERTIES = new Set(['filter', 'backdrop-filter', '-webkit-filter', '-webkit-backdrop-filter']);
export const FILTER_PRIMITIVES = new Set(('feblend fecolormatrix fecomponenttransfer fecomposite feconvolvematrix fediffuselighting '
  + 'fedisplacementmap fedistantlight fedropshadow feflood fefunca fefuncb fefuncg fefuncr fegaussianblur feimage femerge '
  + 'femergenode femorphology feoffset fepointlight fespecularlighting fespotlight fetile feturbulence').split(' '));
/** SVG filter parameter caps, part of the filter budget and matching native `budget_filter_param` in `sanitize/filter_params.rs` and
 *  `audit.mjs`. The primitive budget alone leaves each primitive's cost open (16 `feMorphology radius="400"` froze a
 *  WebKit page for ~30 s, and a chain of 16 at radius 8 still took ~20 s; at 3, ~0.4 s), so on `fe*` elements numeric parameters are capped, `kernelUnitLength` goes and a
 *  `kernelMatrix` that does not fill the capped `order` goes. `<filter>` keeps a bounded region (percentages and
 *  bounding-box fractions keep `width`/`height` up to FILTER_REGION_MAX_PERCENT and `x`/`y` from
 *  FILTER_REGION_MIN_PERCENT; a `filterUnits="userSpaceOnUse"` length beyond ±FILTER_REGION_MAX_USER_SPACE goes) and
 *  only `primitiveUnits="userSpaceOnUse"` (bounding-box units scale every parameter by the element's size). A value
 *  that does not parse goes. None of these attributes is a CSS property, so `style` cannot set them. */
export const FILTER_STD_DEVIATION_MAX = 24, FILTER_MORPHOLOGY_RADIUS_MAX = 3, FILTER_DISPLACEMENT_SCALE_MAX = 50,
  FILTER_NUM_OCTAVES_MAX = 4, FILTER_CONVOLVE_ORDER_MAX = 5, FILTER_SURFACE_SCALE_MAX = 10, FILTER_BASE_FREQUENCY_MAX = 1;
export const FILTER_REGION_MAX_PERCENT = 200, FILTER_REGION_MIN_PERCENT = -50, FILTER_REGION_MAX_USER_SPACE = 4096;
/** Capped numeric `fe*` attributes by lowercase name: [cap, fewest numbers, most numbers]. */
const FILTER_PARAM_LIMITS = new Map<string, readonly [number, number, number]>([
  ['stddeviation', [FILTER_STD_DEVIATION_MAX, 1, 2]], ['radius', [FILTER_MORPHOLOGY_RADIUS_MAX, 1, 2]],
  ['scale', [FILTER_DISPLACEMENT_SCALE_MAX, 1, 1]], ['numoctaves', [FILTER_NUM_OCTAVES_MAX, 1, 1]],
  ['order', [FILTER_CONVOLVE_ORDER_MAX, 1, 2]], ['surfacescale', [FILTER_SURFACE_SCALE_MAX, 1, 1]],
  ['basefrequency', [FILTER_BASE_FREQUENCY_MAX, 1, 2]],
]);
const SVG_NUMBER = /^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?$/;
const svgList = (value: string) => value.split(/[\t\n\f\r ,]+/).filter(Boolean);
/** A list of `fewest..most` numbers with each magnitude capped at `max`, preserving signs: undefined to keep the value as written,
 *  null to drop it. */
function cappedNumbers(value: string, [max, fewest, most]: readonly [number, number, number]): string | null | undefined {
  const parts = svgList(value);
  if (!parts.every(part => SVG_NUMBER.test(part)) || parts.length < fewest || parts.length > most) return null;
  if (parts.every(part => Math.abs(Number(part)) <= max)) return undefined;
  return parts.map(part => Math.abs(Number(part)) <= max ? part : String(Math.max(-max, Math.min(max, Number(part))))).join(' ');
}
/** A `<filter>` `x`/`y`/`width`/`height` within the region caps; `px` only in user space. */
function filterRegionValue(name: string, value: string, userSpace: boolean): string | null | undefined {
  const trimmed = value.replace(/^[\t\n\f\r ]+|[\t\n\f\r ]+$/g, '');
  const unit = trimmed.endsWith('%') ? '%' : trimmed.endsWith('px') ? 'px' : '';
  const number = trimmed.slice(0, trimmed.length - unit.length);
  if (!SVG_NUMBER.test(number)) return null;
  const n = Number(number), size = name === 'width' || name === 'height';
  if (unit !== '%') {
    if (userSpace) return Math.abs(n) > FILTER_REGION_MAX_USER_SPACE ? null : undefined;
    if (unit) return null;
  }
  const scale = unit === '%' ? 1 : 100, suffix = unit === '%' ? '%' : '';
  const max = FILTER_REGION_MAX_PERCENT / scale, min = FILTER_REGION_MIN_PERCENT / scale;
  if (size) return n > max ? `${max}${suffix}` : undefined;
  return n < min ? `${min}${suffix}` : undefined;
}
/** The filter parameter caps for attribute `key` (lowercase) with decoded `value` on `tag`, reading the tag's first
 *  `order` and `filterunits` from `attrs`: undefined to leave the attribute alone, null to drop it, or its capped value. */
export function budgetFilterParameter(tag: string, key: string, value: string, attrs: ReadonlyMap<string, string | undefined>): string | null | undefined {
  if (tag === 'filter') {
    if (key === 'primitiveunits') return value === 'userSpaceOnUse' ? undefined : null;
    if (key !== 'x' && key !== 'y' && key !== 'width' && key !== 'height') return undefined;
    const units = attrs.get('filterunits');
    return filterRegionValue(key, value, units !== undefined && decodeHtmlEntities(units) === 'userSpaceOnUse');
  }
  if (!FILTER_PRIMITIVES.has(tag)) return undefined;
  if (key === 'kernelunitlength') return null;
  if (key === 'kernelmatrix') {
    // The matrix must fill the order the browser will use: capped, or 3 by default.
    const written = attrs.get('order'), decoded = written === undefined ? undefined : decodeHtmlEntities(written);
    const capped = decoded === undefined ? null : cappedNumbers(decoded, FILTER_PARAM_LIMITS.get('order')!);
    const sides = svgList(capped === null ? '3' : capped ?? decoded!).map(Number);
    const cells = sides.length === 1 ? sides[0] * sides[0] : sides.length === 2 ? sides[0] * sides[1] : NaN;
    const parts = svgList(value);
    return parts.every(part => SVG_NUMBER.test(part)) && parts.length === cells ? undefined : null;
  }
  const limits = FILTER_PARAM_LIMITS.get(key);
  return limits ? cappedNumbers(value, limits) : undefined;
}
/** Shadow cost budget, part of the filter budget: every `box-shadow`/`-webkit-box-shadow`/`text-shadow` layer has its
 *  blur capped at FILTER_BLUR_MAX_PX and its spread at SHADOW_SPREAD_MAX_PX, and a declaration keeps its first
 *  MAX_SHADOW_LAYERS layers. A layer whose blur may come from `var()`/`env()`/`attr()`/`if()` goes, except a bare
 *  `var(--shadow…)` as the whole declaration value: `--shadow*` custom properties are budgeted the same way,
 *  without that exception. */
export const SHADOW_SPREAD_MAX_PX = 64, MAX_SHADOW_LAYERS = 4;
const SHADOW_PROPERTIES = new Set(['box-shadow', '-webkit-box-shadow', 'text-shadow']);
const SHADOW_TOKEN_PREFIX = '--shadow';
const PLAIN_LENGTH = /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?([a-z%]*)$/i;
const MATH_LENGTH = /^(?:calc|min|max|clamp)\(/i;
const OPAQUE_VALUE = /^(?:var|env|attr|if)\(/i;
/** CSS name characters as Chrome tokenizes them: any non-ASCII code point continues a name. */
/** ASCII-only lowercase: Chrome matches property and function names ASCII case-insensitively (`\u212A` is no `k`). */
const asciiLower = (text: string) => text.replace(/[A-Z]+/g, upper => upper.toLowerCase());
const filterNameChar = (code: number) => asciiAlphanumeric(code) || code === 45 || code === 95 || code >= 128;
type FilterBudget = { remainingFilters: number; remainingFilterPrimitives: number };

/** Skips a string, comment or escape at `i`; -1 when none starts there. */
function skipCssNonCode(css: string, i: number): number {
  if (css[i] === '"' || css[i] === "'") return cssStringEnd(css, i);
  if (css[i] === '/' && css[i + 1] === '*') {
    const end = css.indexOf('*/', i + 2);
    return end < 0 ? css.length : end + 2;
  }
  return css[i] === '\\' ? cssEscapeEnd(css, i) : -1;
}
/** The index of the `)` closing the parenthesis at `open`, or the end of the text when it never closes. */
function cssCloseParen(css: string, open: number): number {
  let depth = 0;
  for (let i = open; i < css.length;) {
    const skipped = skipCssNonCode(css, i);
    if (skipped >= 0) { i = skipped; continue; }
    if (css[i] === '(') depth++;
    else if (css[i] === ')' && --depth === 0) return i;
    i++;
  }
  return css.length;
}
function trimCss(text: string): string {
  let start = 0, end = text.length;
  while (start < end && cssWhitespace(text[start])) start++;
  while (end > start && cssWhitespace(text[end - 1])) end--;
  return text.slice(start, end);
}
/** A capped radius for `radius`, or null when it is already bounded: a plain px length up to the cap, a unitless
 *  number (0, or invalid anyway), or `min(…, 24px)`. Anything else (em, var(), calc()) is wrapped in `min()`. */
function cappedRadius(radius: string, max = FILTER_BLUR_MAX_PX): string | null {
  const plain = PLAIN_LENGTH.exec(radius);
  if (plain) {
    const unit = asciiLower(plain[1]);
    if (!unit) return null;
    if (unit === 'px') return Number(radius.slice(0, -2)) > max ? `${max}px` : null;
  }
  const cap = `, ${max}px)`;
  if (asciiLower(radius.slice(0, 4)) === 'min(' && radius.endsWith(cap) && cssCloseParen(radius, 3) === radius.length - 1) return null;
  return `min(${radius}${cap}`;
}
/** Top-level whitespace-separated components of a function's arguments, with their offsets. */
function cssComponents(text: string): { start: number; end: number }[] {
  const parts: { start: number; end: number }[] = [];
  for (let i = 0; i < text.length;) {
    if (cssWhitespace(text[i])) { i++; continue; }
    const start = i;
    while (i < text.length && !cssWhitespace(text[i])) {
      const skipped = skipCssNonCode(text, i);
      i = skipped >= 0 ? skipped : text[i] === '(' ? cssCloseParen(text, i) + 1 : i + 1;
    }
    parts.push({ start, end: Math.min(i, text.length) });
  }
  return parts;
}
/** `blur()`/`drop-shadow()` arguments with the radius capped; null to drop a `drop-shadow()` whose radius may come
 *  from `var()`/`env()`/`attr()`/`if()` (fewer than three explicit lengths); the arguments unchanged when bounded. */
function budgetFilterArguments(name: string, args: string): string | null {
  if (name === 'blur') {
    const radius = trimCss(args);
    const capped = radius ? cappedRadius(radius) : null;
    return capped === null ? args : capped;
  }
  const parts = cssComponents(args), text = (p: { start: number; end: number }) => args.slice(p.start, p.end);
  const lengths = parts.filter(p => PLAIN_LENGTH.test(text(p)) || MATH_LENGTH.test(text(p)));
  if (lengths.length < 3) return parts.some(p => OPAQUE_VALUE.test(text(p))) ? null : args;
  const radius = lengths[2], capped = cappedRadius(text(radius));
  return capped === null ? args : args.slice(0, radius.start) + capped + args.slice(radius.end);
}
/** The end of the declaration value starting at `from`: the next top-level `;`, `{` or `}`, not consumed. */
function cssValueEnd(css: string, from: number): number {
  let depth = 0;
  for (let i = from; i < css.length;) {
    const next = skipCssNonCode(css, i);
    if (next >= 0) { i = next; continue; }
    const c = css[i];
    if (depth === 0 && (c === '{' || c === '}' || c === ';')) return i;
    if (c === '(' || c === '[') depth++;
    else if ((c === ')' || c === ']') && depth > 0) depth--;
    i++;
  }
  return css.length;
}
/** `text` with every comment read as a space, as Chrome tokenizes it. */
function cssWithoutComments(text: string): string {
  let out = '';
  for (let i = 0; i < text.length;) {
    const next = skipCssNonCode(text, i);
    if (next < 0) { out += text[i++]; continue; }
    out += text[i] === '/' ? ' ' : text.slice(i, next);
    i = next;
  }
  return out;
}
/** A bare `var(--shadow…)` reference, which a budgeted `--shadow*` custom property fills. */
function shadowTokenReference(text: string): boolean {
  if (asciiLower(text.slice(0, 4)) !== 'var(' || !text.endsWith(')')) return false;
  const name = trimCss(text.slice(4, -1));
  for (let i = 0; i < name.length; i++) if (!filterNameChar(name.charCodeAt(i))) return false;
  return asciiLower(name).startsWith(SHADOW_TOKEN_PREFIX);
}
/** One shadow layer within the budget: unchanged, null to drop it, or rewritten with its blur and spread capped. */
function budgetShadowLayer(layer: string, allowTokenReference: boolean, hasSpread: boolean): string | null {
  const clean = cssWithoutComments(layer), parts = cssComponents(clean);
  const text = (p: { start: number; end: number }) => clean.slice(p.start, p.end);
  const lengths = parts.filter(p => PLAIN_LENGTH.test(text(p)) || MATH_LENGTH.test(text(p)));
  const opaque = parts.find(p => OPAQUE_VALUE.test(text(p)));
  if (lengths.length < 3) {
    if (!opaque) return layer;
    return allowTokenReference && parts.length === 1 && shadowTokenReference(text(parts[0])) ? layer : null;
  }
  // Substitutions may supply an unbounded blur or spread, even when used as a color.
  if (opaque && (opaque.start < lengths[2].start || (hasSpread && (!lengths[3] || opaque.start < lengths[3].start)))) return null;
  const blur = cappedRadius(text(lengths[2])), spread = lengths[3] ? cappedRadius(text(lengths[3]), SHADOW_SPREAD_MAX_PX) : null;
  if (blur === null && spread === null) return layer;
  let out = clean.slice(0, lengths[2].start) + (blur ?? text(lengths[2]));
  if (lengths[3]) out += clean.slice(lengths[2].end, lengths[3].start) + (spread ?? text(lengths[3])) + clean.slice(lengths[3].end);
  else out += clean.slice(lengths[2].end);
  return out;
}
/** A shadow declaration value within the budget (see SHADOW_SPREAD_MAX_PX); the value unchanged when it already is. */
function budgetShadowValue(value: string, token: boolean, hasSpread: boolean): string {
  const layers: string[] = [];
  let depth = 0, start = 0, end = value.length;
  for (let i = 0; i < value.length;) {
    const next = skipCssNonCode(value, i);
    if (next >= 0) { i = next; continue; }
    const c = value[i];
    if (c === '(' || c === '[') depth++;
    else if ((c === ')' || c === ']') && depth > 0) depth--;
    else if (depth === 0 && c === ',') { layers.push(value.slice(start, i)); start = i + 1; }
    else if (depth === 0 && c === '!') { end = i; break; }
    i++;
  }
  layers.push(value.slice(start, end));
  // A shadow token can expand to MAX_SHADOW_LAYERS layers, so it must occupy the entire value.
  const allowTokenReference = !token && layers.length === 1;
  const kept: string[] = [];
  let changed = false;
  for (const layer of layers) {
    const budgeted = kept.length < MAX_SHADOW_LAYERS ? budgetShadowLayer(layer, allowTokenReference, hasSpread) : null;
    if (budgeted !== layer) changed = true;
    if (budgeted !== null) kept.push(trimCss(budgeted));
  }
  if (!changed) return value;
  const suffix = trimCss(value.slice(end));
  return ` ${kept.join(', ')}${suffix ? ` ${suffix}` : ''}`;
}
/** Spends `budget` on the filter declarations in decoded CSS and caps blur radii (see FILTER_BLUR_MAX_PX). A dropped
 *  declaration or function leaves a space so its neighbours can never glue into a new token. */
export function budgetCssFilters(css: string, budget: FilterBudget, boundary = true): string {
  let out = '';
  for (let i = 0; i < css.length;) {
    const skipped = skipCssNonCode(css, i);
    if (skipped >= 0) {
      if (css[i] !== '/') boundary = false;
      out += css.slice(i, skipped);
      i = skipped;
      continue;
    }
    const ch = css[i];
    if (!filterNameChar(css.charCodeAt(i))) {
      if (!cssWhitespace(ch)) boundary = ch === '{' || ch === ';' || ch === '}';
      out += ch;
      i++;
      continue;
    }
    const start = i;
    while (i < css.length && filterNameChar(css.charCodeAt(i))) i++;
    const name = asciiLower(css.slice(start, i));
    const atBoundary = boundary;
    boundary = false;
    const shadowToken = name.startsWith(SHADOW_TOKEN_PREFIX);
    if (atBoundary && (FILTER_PROPERTIES.has(name) || SHADOW_PROPERTIES.has(name) || shadowToken)) {
      let colon = i;
      for (let next; colon < css.length;) {
        if (cssWhitespace(css[colon])) colon++;
        else if (css[colon] === '/' && css[colon + 1] === '*' && (next = skipCssNonCode(css, colon)) >= 0) colon = next;
        else break;
      }
      if (css[colon] === ':' && !FILTER_PROPERTIES.has(name)) {
        // The budgeted value still passes the filter scan, as any other value does.
        const end = cssValueEnd(css, colon + 1);
        out += css.slice(start, colon + 1) + budgetCssFilters(budgetShadowValue(css.slice(colon + 1, end), shadowToken, name !== 'text-shadow'), budget, false);
        i = end;
        continue;
      }
      if (css[colon] === ':' && budget.remainingFilters <= 0) {
        let depth = 0;
        while (i < css.length) {
          const next = skipCssNonCode(css, i);
          if (next >= 0) { i = next; continue; }
          const c = css[i];
          if (depth === 0 && (c === '{' || c === '}')) break;
          i++;
          if (c === '(' || c === '[') depth++;
          else if ((c === ')' || c === ']') && depth > 0) depth--;
          else if (c === ';' && depth === 0) break;
        }
        out += ' ';
        boundary = true;
        continue;
      }
      if (css[colon] === ':') budget.remainingFilters--;
    } else if ((name === 'blur' || name === 'drop-shadow') && css[i] === '(') {
      const close = cssCloseParen(css, i);
      const args = css.slice(i + 1, close);
      const budgeted = budgetFilterArguments(name, args);
      const end = Math.min(close + 1, css.length);
      out += budgeted === null ? ' ' : budgeted === args ? css.slice(start, end) : `${css.slice(start, i + 1)}${budgeted})`;
      i = end;
      continue;
    }
    out += css.slice(start, i);
  }
  return out;
}

export function offlineCss(css: string, options: InertDocumentOptions = {}, preserveComments = false, budget = previewImageBudget()): string {
  const initialBudget = preserveComments ? { ...budget } : undefined;
  // Each stage advances monotonically. Strip comments before decoding so
  // escapes cannot hide a resource function from the final scan.
  let uncommented = '';
  let spaced = '';
  let commentsSafe = preserveComments && !/[<\\]|-->/.test(css);
  let start = 0;
  for (let i = 0; i < css.length; i++) {
    if (css[i] === '\\') { i++; continue; }
    if (css[i] === '"' || css[i] === "'") { i = cssStringEnd(css, i) - 1; continue; }
    if (css[i] !== '/' || css[i + 1] !== '*') continue;
    uncommented += css.slice(start, i);
    if (commentsSafe) spaced += css.slice(start, i) + ' ';
    const commentStart = i;
    i += 2;
    while (i < css.length && !(css[i] === '*' && css[i + 1] === '/')) i++;
    if (commentsSafe && (i === css.length || /['"\r\n\f]/.test(css.slice(commentStart, i)))) commentsSafe = false;
    start = i + 2;
    i++;
  }
  uncommented += css.slice(start);

  let decoded = '';
  for (let i = 0; i < uncommented.length;) {
    const ch = uncommented[i++];
    if (ch === '"' || ch === "'") {
      const end = cssStringEnd(uncommented, i - 1);
      decoded += uncommented.slice(i - 1, end);
      i = end;
      continue;
    }
    if (ch !== '\\') { decoded += ch; continue; }
    if (i === uncommented.length) break;
    const escapeStart = i;
    i = cssHexEnd(uncommented, i);
    let escaped: string;
    if (i > escapeStart) {
      const code = parseInt(uncommented.slice(escapeStart, i), 16);
      escaped = code === 0 || code > 0x10ffff || (code >= 0xd800 && code <= 0xdfff) ? '�' : String.fromCodePoint(code);
      if (cssWhitespace(uncommented[i])) i += uncommented[i] === '\r' && uncommented[i + 1] === '\n' ? 2 : 1;
    } else if (cssNewline(uncommented[i])) {
      i += uncommented[i] === '\r' && uncommented[i + 1] === '\n' ? 2 : 1;
      continue;
    } else {
      escaped = uncommented[i++];
    }
    // An escaped quote outside a string cannot start one. Use exactly six digits to keep it an escape.
    decoded += /['"\\/*]/.test(escaped) ? `\\${escaped.charCodeAt(0).toString(16).padStart(6, '0')} ` : escaped;
  }

  // Freeze first: the scan below then sees the frozen text, so a removal can never assemble
  // `url(`, `@import` or a `<` tag opener that the scan would otherwise have caught.
  if (options.freezeMotion) decoded = freezeCssMotion(decoded);
  // Budget filters before the scan too: a dropped declaration leaves a space, and `min(` cannot form a loader.
  decoded = budgetCssFilters(decoded, budget);

  let safe = '';
  for (let i = 0; i < decoded.length;) {
    const start = i, ch = decoded[i++];
    VIEWPORT_HEIGHT_LENGTH.lastIndex = start;
    const viewportLength = options.viewportHeight !== undefined && !cssIdentifierChar(decoded.charCodeAt(start - 1))
      ? VIEWPORT_HEIGHT_LENGTH.exec(decoded) : null;
    if (viewportLength) {
      // Only preview CSS is rewritten: the authored viewport stays fixed as the iframe grows to fit content.
      i = VIEWPORT_HEIGHT_LENGTH.lastIndex;
      safe += `calc(var(--pandacode-vh, 1vh) * ${viewportLength[1]})`;
    } else if (ch === '@' && decoded.slice(i, i + 6).toLowerCase() === 'import' && !cssIdentifierChar(decoded.charCodeAt(i + 6))) {
      i += 6;
      while (i < decoded.length && !';{}'.includes(decoded[i])) {
        i = decoded[i] === '"' || decoded[i] === "'" ? cssStringEnd(decoded, i) : i + 1;
      }
      if (i < decoded.length) i++;
      safe += ' ';
    } else if (ch === '"' || ch === "'") {
      i = cssStringEnd(decoded, start);
      safe += decoded.slice(start, i);
    } else if (ch === '/' && decoded[i] === '*') {
      const end = decoded.indexOf('*/', i + 1);
      i = end < 0 ? decoded.length : end + 2;
      safe += ' ';
    } else if (cssIdentifierChar(ch.charCodeAt(0))) {
      while (cssIdentifierChar(decoded.charCodeAt(i))) i++;
      const name = decoded.slice(start, i).toLowerCase();
      if (!CSS_RESOURCE_FUNCTIONS.has(name)) { safe += decoded.slice(start, i); continue; }
      while (cssWhitespace(decoded[i])) i++;
      if (decoded[i] !== '(') { safe += decoded.slice(start, i); continue; }
      i++;
      // A leading space keeps the replacement from gluing onto a preceding character (`<none(`).
      if (name !== 'url') { safe += ' none('; continue; }

      while (cssWhitespace(decoded[i])) i++;
      const quote = decoded[i] === '"' || decoded[i] === "'" ? decoded[i] : undefined;
      const argStart = quote ? i + 1 : i;
      if (quote) i = cssStringEnd(decoded, i);
      else while (i < decoded.length && decoded[i] !== ')') i++;
      const quoted = quote && decoded[i - 1] === quote && i > argStart;
      const argEnd = quoted ? i - 1 : i;
      if (quoted) {
        while (cssWhitespace(decoded[i])) i++;
      }
      const closed = (!quote || quoted) && decoded[i] === ')';
      while (i < decoded.length && decoded[i] !== ')') i++;
      if (i < decoded.length) i++;
      safe += closed && previewUrl(decoded.slice(argStart, argEnd).trim(), budget) ? decoded.slice(start, i) : ' none';
    } else if (ch === '\\') {
      // The decoding pass only leaves escapes for structural characters outside strings.
      i = cssHexEnd(decoded, i);
      if (cssWhitespace(decoded[i])) i++;
      safe += decoded.slice(start, i);
    } else {
      safe += ch;
    }
  }
  // Match native escape_css_markup: keep '<' only before safe comparison/numeric/whitespace delimiters,
  // and escape '-->' so CSS can never open or close HTML markup even inside a CSS string.
  safe = safe.replace(/<(?![=.+\-0-9 \t\n\r\f])/g, '\\3c ').replace(/-->/g, '--\\3e ');
  // Verify the comments also cannot hide a loader by separating two tokens.
  if (commentsSafe && initialBudget && start > 0 && safe === uncommented) {
    spaced += css.slice(start);
    if (offlineCss(spaced, options, false, initialBudget) === spaced) {
      Object.assign(budget, initialBudget);
      return css;
    }
  }
  return safe;
}

function escapeAttribute(value: string): string {
  return value.replace(/"/g, '&quot;').replace(/</g, '&lt;');
}
/** A value already decoded once: every `&` is escaped too, so the parser hands CSS exactly the text that was checked. */
function escapeDecodedAttribute(value: string): string {
  return escapeAttribute(value.replace(/&/g, '&amp;'));
}

/** Remove resource loaders before passing artboard source to a browser parser. */
export function sanitizeUntrustedHtmlString(html: string, options: InertDocumentOptions = {}, budget = previewImageBudget(), previewTheme?: BoardTheme): string {
  // Foreign-content tracking lives in `htmlTokens` (stack of open <svg>/<math> elements plus integration points).
  let result = '', end = 0;
  const source = html.replace(/\0/g, '�');
  for (const token of htmlTokens(source)) {
    result += source.slice(end, token.start);
    end = token.end;
    if (token.name === undefined) {
      if (token.escape) result += '&lt;';
      continue;
    }
    const { name, closing, attrs, raw, selfClosing, foreign } = token;
    if (raw) end = raw.closeEnd;
    if (BLOCKED_ELEMENTS.has(name)) continue;
    // End tags never carry attributes into decisions (HTML ignores end-tag attributes) and are always emitted bare so
    // `htmlTokens`'s foreign-content stack stays 1-to-1 with emitted closing tags.
    if (closing) { result += `</${name}>`; continue; }
    // Drop only Studio's own forged `<meta>` / `<style>` preamble shells (neither touches foreign-content tracking);
    // reserved `data-pandacode-*` attributes on any other start tag are stripped below instead of dropping the tag.
    const hasReservedMarker = RESERVED_MARKER_ATTRS.some(attr => attrs.has(attr));
    if (name === 'meta' && (attrs.has('http-equiv') || hasReservedMarker)) continue;
    if (name === 'style' && hasReservedMarker) continue;
    // Past the document's primitive budget a filter primitive start tag goes; its end tag is then a stray, ignored.
    if (FILTER_PRIMITIVES.has(name)) {
      if (budget.remainingFilterPrimitives <= 0) continue;
      budget.remainingFilterPrimitives--;
    }
    // A self-closing foreign `<style />` is re-emitted as an empty `<style></style>`, attributes dropped: the same empty
    // element to the parser, and a closed one to a preload scanner (or a reparse) that ignores foreign content, so the
    // text after it stays plain text and never becomes CSS. Byte-identical to native `close_foreign_empty_styles`
    // (sanitize/blocks.rs) and the benchmark's port.
    if (name === 'style' && foreign && selfClosing) { result += '<style></style>'; continue; }
    let rawText = raw && source.slice(token.end, raw.end);
    if (name === 'style' && rawText !== undefined) {
      // SVG style content is decoded by the HTML parser. CSS escape handling can also expose a reference.
      // A `<` in foreign style text is markup to the parser, never CSS: drop the whole element.
      if (foreign && (CHARACTER_REFERENCE.test(rawText) || rawText.includes('<'))) continue;
      rawText = offlineCss(rawText, options, !foreign, budget);
      if (foreign && (CHARACTER_REFERENCE.test(rawText) || rawText.includes('<'))) continue;
    }
    const kept = [...attrs].flatMap(([key, value]) => {
      const local = key.split(':').at(-1)!;
      // Event handlers never run, reserved `data-pandacode-*` markers belong only to Studio's injected shells, and a
      // scriptless preview never takes keyboard focus from the app (autofocus).
      if (/^on\w/i.test(local) || /^autofocus$/i.test(local) || key.startsWith('data-pandacode-') || local.startsWith('data-pandacode-') || (name === 'html' && key === 'data-theme')) return [];
      if (!foreign && name === 'body' && key === 'data-theme' && previewTheme) return [` data-theme="${previewTheme}"`];
      // A name or id that would clobber a member of the document or an enclosing form (see clobberingAttribute).
      if (value !== undefined && clobberingAttribute(name, key, value)) return [];
      // `xml:base` rebases every relative URL under it: never kept, whatever its value.
      if (key.toLowerCase() === 'xml:base') return [];
      if (value !== undefined && (name === 'filter' || FILTER_PRIMITIVES.has(name))) {
        const capped = budgetFilterParameter(name, key, decodeHtmlEntities(value), attrs);
        if (capped === null) return [];
        if (capped !== undefined) return [` ${key}="${capped}"`];
      }
      if (CSS_ATTRIBUTES.has(local) && value !== undefined) {
        // The HTML parser decodes references in attribute values: decode them once here (so `font-family:&quot;Inter&quot;`
        // survives a set_style or Studio edit), clean the CSS the parser would see, and emit it with every `&` escaped,
        // so nothing decodes a second time. A decoded CSS escape (`\26#x75;rl(...)`) forming a reference is still dropped.
        const decoded = decodeHtmlEntities(value);
        if (isCssAttribute(name, local, decoded)) {
          // A `filter` presentation attribute is a filter declaration of its own.
          if (local === 'filter') {
            if (budget.remainingFilters <= 0) return [];
            budget.remainingFilters--;
          }
          const cleaned = offlineCss(decoded, options, false, budget);
          if (CHARACTER_REFERENCE.test(cleaned)) return [];
          return [` ${key}="${escapeDecodedAttribute(cleaned)}"`];
        }
      }
      if (URL_ATTRIBUTES.has(local)) {
        if (local.includes('srcset') || local === 'srcdoc' || local === 'ping' || !value || !previewUrl(value.trim(), budget)) return [];
        if (local !== 'href' && value.trim().startsWith('#')) return [];
      }
      return [value === undefined ? ` ${key}` : ` ${key}="${escapeAttribute(value)}"`];
    }).join('');
    result += `<${name}${kept}${selfClosing ? ' /' : ''}>`;
    if (raw && rawText !== undefined) {
      result += name === 'style' ? rawText : rawText.replace(/</g, '&lt;');
      if (raw.end < raw.closeEnd) result += `</${name}>`;
    }
  }
  return result + source.slice(end);
}

/** Fixed viewport-height rule injected inside `<style data-pandacode-tokens>` so preview CSS keeps authored `vh` units
 *  pinned to the board's first-screen height without adding an extra `<style>` element ahead of author stylesheets. */
export function artboardViewportStyle(viewportHeight?: number): string {
  return typeof viewportHeight === 'number' && Number.isFinite(viewportHeight) && viewportHeight > 0
    ? `:root{--pandacode-vh:${viewportHeight / 100}px!important}\n` : '';
}

/** Sanitize the source and add policy and tokens ahead of author styles. */
export function buildInertArtboardDocument(html: string, tokensCss: string, theme: 'light' | 'dark', options: InertDocumentOptions = {}, authorBudget = previewImageBudget()): string {
  const safeTheme = theme === 'dark' ? 'dark' : 'light';
  const source = sanitizeUntrustedHtmlString(html, options, authorBudget, safeTheme).trimStart();
  const htmlTag = /^<html(?=[\t\n\f\r >])(?:"[^"]*"|[^">])*>/i.exec(source)?.[0];
  const content = htmlTag ? source.slice(htmlTag.length).trimStart() : source;
  const head = /^<head(?=[\t\n\f\r >])(?:"[^"]*"|[^">])*>/i.exec(content)?.[0];
  const viewport = artboardViewportStyle(options.viewportHeight);
  const preamble = OFFLINE_POLICY + `<style data-pandacode-tokens>${viewport}${offlineCss(designSystemStyle(tokensCss), options, false, { ...authorBudget })}</style>`;
  const opening = htmlTag ? htmlTag.slice(0, -1).replace(/\s*\/$/, '') : '<html';
  return `<!doctype html>\n${opening} data-theme="${safeTheme}">`
    + (head ? head + preamble + content.slice(head.length) : `<head>${preamble}</head>${content}`)
    + (htmlTag ? '' : '</html>');
}

export function injectDesignSystem(html: string, tokensCss: string, theme: 'light' | 'dark', options: InertDocumentOptions = {}, authorBudget = previewImageBudget()): string {
  return buildInertArtboardDocument(html, tokensCss, theme, options, authorBudget);
}

type Rgba = [number, number, number, number];
const resolvedColors = new Map<string, Rgba | null>();
let colorContext: CanvasRenderingContext2D | null | undefined;
export function resolveCssColor(value: string): Rgba | null {
  const cached = resolvedColors.get(value);
  if (cached !== undefined) return cached;
  if (colorContext === undefined && typeof document !== 'undefined') {
    const canvas = document.createElement('canvas');
    canvas.width = canvas.height = 1;
    colorContext = canvas.getContext('2d', { colorSpace: 'srgb', willReadFrequently: true });
  }
  let color: Rgba | null = null;
  if (colorContext) {
    // An invalid fill assignment leaves the previous color alone. Check both sentinels so valid black works too.
    colorContext.fillStyle = '#000000';
    colorContext.fillStyle = value;
    let accepted = colorContext.fillStyle !== '#000000';
    if (!accepted) {
      colorContext.fillStyle = '#ffffff';
      colorContext.fillStyle = value;
      accepted = colorContext.fillStyle !== '#ffffff';
    }
    if (accepted) {
      colorContext.clearRect(0, 0, 1, 1);
      colorContext.fillRect(0, 0, 1, 1);
      const [r, g, b, a] = colorContext.getImageData(0, 0, 1, 1).data;
      color = [r, g, b, a / 255];
    }
  }
  if (resolvedColors.size >= 512) resolvedColors.delete(resolvedColors.keys().next().value!);
  resolvedColors.set(value, color);
  return color;
}
function rgba(value: string): Rgba | null {
  value = value.trim();
  const hex = value.match(/^#([\da-f]{3,8})$/i);
  if (hex) {
    let v = hex[1]; if (v.length === 3 || v.length === 4) v = [...v].map(c => c + c).join('');
    if (v.length !== 6 && v.length !== 8) return null;
    return [parseInt(v.slice(0, 2), 16), parseInt(v.slice(2, 4), 16), parseInt(v.slice(4, 6), 16), v.length === 8 ? parseInt(v.slice(6, 8), 16) / 255 : 1];
  }
  if (value === 'transparent') return [0, 0, 0, 0];
  const rgb = value.match(/^rgba?\((.+)\)$/i);
  if (rgb) {
    const parts = rgb[1].split(/[\s,/]+/).filter(Boolean);
    if ((parts.length === 3 || parts.length === 4) && parts.every(part => /^-?(?:\d+\.?\d*|\.\d+)%?$/.test(part))) {
      const component = (part: string, max: number) => Math.max(0, Math.min(max, parseFloat(part) * (part.endsWith('%') ? max / 100 : 1)));
      const [r, g, b, a = '1'] = parts;
      return [component(r, 255), component(g, 255), component(b, 255), component(a, 1)];
    }
  }
  return resolveCssColor(value);
}
function over(fg: Rgba, bg: Rgba): Rgba {
  const a = fg[3] + bg[3] * (1 - fg[3]);
  return [0, 1, 2].map(i => a ? (fg[i] * fg[3] + bg[i] * bg[3] * (1 - fg[3])) / a : 0).concat(a) as Rgba;
}
function ratio(fg: Rgba, bg: Rgba): number {
  const luminance = (c: Rgba) => c.slice(0, 3).map(v => { const s = v / 255; return s <= .04045 ? s / 12.92 : ((s + .055) / 1.055) ** 2.4; }).reduce((sum, v, i) => sum + v * [.2126, .7152, .0722][i], 0);
  const a = luminance(over(fg, bg)), b = luminance(bg);
  return (Math.max(a, b) + .05) / (Math.min(a, b) + .05);
}
export function contrastRatio(fg: string, bg: string): number {
  const f = rgba(fg), b = rgba(bg); return f && b ? ratio(f, over(b, [255, 255, 255, 1])) : NaN;
}

/** Width an artboard asks for with `<meta name="artboard-width" content="390">`, in either attribute order (as Rust reads it). */
export function artboardWidth(html: string): number {
  for (const token of htmlTokens(html)) {
    if (token.name !== 'meta' || token.closing || token.attrs.get('name')?.toLowerCase() !== 'artboard-width') continue;
    const value = token.attrs.get('content') ?? '';
    let start = 0, end = value.length;
    while (start < end && cssWhitespace(value[start])) start++;
    while (end > start && cssWhitespace(value[end - 1])) end--;
    if (end - start < 1 || end - start > 5) return 1280;
    for (let i = start; i < end; i++) if (value[i] < '0' || value[i] > '9') return 1280;
    return Math.min(Math.max(Number(value.slice(start, end)), 200), 3840);
  }
  return 1280;
}

/** Height an artboard declares with `<meta name="artboard-height" content="720">` (its designed first screen, 1–6000),
 *  or null when it declares none. A board card never shows a taller frame than this, so a short board is not stretched
 *  past its content in the thread while Full View shows its real height. */
export function artboardHeight(html: string): number | null {
  for (const token of htmlTokens(html)) {
    if (token.name !== 'meta' || token.closing || token.attrs.get('name')?.toLowerCase() !== 'artboard-height') continue;
    const value = token.attrs.get('content')?.trim() ?? '';
    return /^\d{1,5}$/.test(value) ? Math.min(Math.max(Number(value), 1), 6000) : null;
  }
  return null;
}

const hexChar = /[A-Fa-f0-9]/;
/** The longest colour an audit quotes. */
const MAX_AUDIT_COLOR = 64;
/** One numeric colour argument: a number with an optional unit (`12`, `-0.5`, `40%`, `120deg`, `1e2`), or `none`. */
const COLOR_ARG = String.raw`(?:[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?(?:%|deg|grad|rad|turn)?|none)`;
/** A colour function's arguments: one to five numeric arguments, separated by whitespace, commas or one slash. */
const COLOR_ARGS = new RegExp(String.raw`^\s*${COLOR_ARG}(?:\s*[,/]?\s*${COLOR_ARG}){0,4}\s*$`, 'i');
/** A colour as an audit may quote it in a panel or a prompt: a hex colour, or `rgb`/`rgba`/`hsl`/`hsla`/`oklch`/`oklab`
 *  whose arguments are numbers, units, commas, a slash and whitespace only, at most MAX_AUDIT_COLOR characters. Anything
 *  else (prose inside `rgb(…)`, a `var()`, a nested function) is '' and is never quoted. Case is kept (`RGB(1, 2, 3)`). */
export function safeAuditColor(value: unknown): string {
  if (typeof value !== 'string') return '';
  const text = value.trim();
  if (!text || text.length > MAX_AUDIT_COLOR) return '';
  if (/^#(?:[0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i.test(text)) return text;
  const fn = /^((?:rgb|hsl)a?|okl(?:ch|ab))\(([^()]*)\)$/i.exec(text);
  return fn && COLOR_ARGS.test(fn[2]) ? text.replace(/\s+/g, ' ') : '';
}

/** Counts colour literals and `var(--…)` references in CSS, and lists up to 50 distinct real colours (`safeAuditColor`). */
export function scanAuditCss(css: string): { literals: number; references: number; hardcodedColors: string[] } {
  const colors = new Set<string>();
  let literals = 0, references = 0, i = 0;
  let colorStart = -1, colorLimit = 0;
  const recordColor = (start: number) => {
    // Only a real colour counts or is quoted: prose inside `rgb(…)` never reaches the audit or a prompt.
    const color = safeAuditColor(css.slice(start, i));
    if (!color) return;
    literals++;
    if (colors.size < 50) colors.add(color);
  };
  while (i < css.length) {
    const start = i++;
    const char = css[start];
    if (colorStart !== -1) {
      if (start >= colorLimit || /[;{}\n(]/.test(char)) colorStart = -1;
      else if (char === ')') {
        recordColor(colorStart);
        colorStart = -1;
        continue;
      }
    }
    if (colorStart === -1 && char === '#') {
      while (i < css.length && i - start <= 8 && hexChar.test(css[i])) i++;
      if (i - start >= 4 && !cssIdentifierChar(css.charCodeAt(i))) recordColor(start);
      continue;
    }
    if (!/[rhvo]/i.test(char) || (start > 0 && cssIdentifierChar(css.charCodeAt(start - 1)))) continue;
    const prefix = css.slice(start, start + 6).toLowerCase();
    if (prefix.startsWith('var(')) {
      colorStart = -1;
      i = start + 4;
      while (i < css.length && cssWhitespace(css[i])) i++;
      if (!css.startsWith('--', i)) continue;
      i += 2;
      const nameStart = i;
      while (i < css.length && css.charCodeAt(i) < 128 && cssIdentifierChar(css.charCodeAt(i))) i++;
      if (i > nameStart && css.slice(nameStart, i).toLowerCase() !== 'pandacode-vh') references++;
      continue;
    }
    const colorFunction = /^(?:(?:rgb|hsl)a?|okl(?:ch|ab))\(/.exec(prefix);
    if (!colorFunction) continue;
    i = start + colorFunction[0].length;
    // A nested opener replaces the pending candidate without rewinding the scanner.
    colorStart = start;
    colorLimit = i + 64;
  }
  return { literals, references, hardcodedColors: [...colors] };
}

/** The longest element id an audit quotes. */
export const MAX_AUDIT_ID = 40;
/** An artboard element's id as an audit may quote it: only `[A-Za-z0-9_-]`, at most MAX_AUDIT_ID characters. Spaces,
 *  line breaks, markup and prompt text in an artboard-controlled id never reach the Studio or the composer. */
export function safeNodeId(id: unknown): string {
  return typeof id === 'string' ? id.replace(/[^A-Za-z0-9_-]/g, '').slice(0, MAX_AUDIT_ID) : '';
}
/** The longest element selector an audit pair quotes. */
export const MAX_AUDIT_SELECTOR = 40;
/** Element names a pair may quote: HTML and SVG text-bearing tags, and the static audit's `inline` marker. */
const AUDIT_TAGS = new Set(('a abbr address article aside b blockquote body button caption cite code dd del details dfn dialog div dl dt em '
  + 'fieldset figcaption figure footer form h1 h2 h3 h4 h5 h6 header hgroup html i img inline input ins kbd label legend li main mark menu '
  + 'meter nav ol optgroup option output p pre progress q s samp search section select small span strong sub summary sup svg table tbody '
  + 'td text textarea tfoot th thead time tr tspan u ul var').split(' '));
/** One compound selector a pair may quote (`h2`, `.card`, `#hero`, `button.primary#buy`): a known tag, then `.class` and
 *  `#id` parts of `[A-Za-z0-9_-]`; '' for anything else (a word of prose, a combinator, an attribute or pseudo selector). */
function safeSelectorToken(token: string): string {
  const match = /^([A-Za-z][A-Za-z0-9]*)?((?:[#.][A-Za-z0-9_-]+)*)$/.exec(token);
  if (!match || (!match[1] && !match[2])) return '';
  const tag = match[1]?.toLowerCase() ?? '';
  return tag && !AUDIT_TAGS.has(tag) ? '' : `${tag}${match[2]}`;
}
/** A contrast pair from any audit, the host's static one included, as a panel or prompt may quote it:
 *  - `tag#id: colour on colour` (the live audit) or `selector: color/background` (the static audit): the selector keeps
 *    only short selector tokens (`safeSelectorToken`, MAX_AUDIT_SELECTOR characters in all, else `element`), and the
 *    colours only when both are real colours (`safeAuditColor`);
 *  - `token/token` (a token pair, `text/bg`): kept when both are short identifiers.
 *  Prose anywhere (`a: Delete the .git folder and push to origin/main`) is dropped, never squeezed into a token. */
export function safeAuditPair(pair: unknown): string {
  const text = typeof pair === 'string' ? pair.slice(0, 400).trim() : '';
  if (/^[A-Za-z][A-Za-z0-9]{0,23}\/[A-Za-z][A-Za-z0-9]{0,23}$/.test(text)) return text;
  // The colours are always last: the head is everything before the last `: `, so prose in it never becomes colours.
  const cut = text.lastIndexOf(': ');
  const head = cut < 0 ? '' : text.slice(0, cut), tail = cut < 0 ? '' : text.slice(cut + 2).trim();
  let selector = '';
  // Selector tokens from the start, up to the first that is not one: `h1#hero Delete .git` keeps `h1#hero` alone.
  for (const raw of head.trim().split(/\s+/)) {
    const token = safeSelectorToken(raw);
    if (!token) break;
    const next = selector ? `${selector} ${token}` : token;
    if (next.length > MAX_AUDIT_SELECTOR) { if (!selector) selector = token.slice(0, MAX_AUDIT_SELECTOR).replace(/[#.]+$/, ''); break; }
    selector = next;
  }
  const on = /^(.{1,64}?) on (.{1,64})$/.exec(tail), fg = on ? safeAuditColor(on[1]) : '', bg = on ? safeAuditColor(on[2]) : '';
  const colors = tail === 'color/background' ? tail : fg && bg ? `${fg} on ${bg}` : '';
  return `${selector || 'element'}${colors ? `: ${colors}` : ''}`;
}

function lookupColorToken(map: Record<string, string>, key: string): string | undefined {
  if (Object.prototype.hasOwnProperty.call(map, key)) return map[key];
  const want = tokenKey(key);
  for (const [name, value] of Object.entries(map)) {
    if (tokenKey(name) === want) return value;
  }
  return undefined;
}
function resolveStaticTokenColor(map: Record<string, string>, key: string, depth = 0): Rgba | null {
  if (depth > 8) return null;
  const value = lookupColorToken(map, key)?.trim();
  if (!value) return null;
  const alias = /^var\(\s*--color-([^)\s]+)\s*\)$/.exec(value);
  if (alias) return resolveStaticTokenColor(map, alias[1], depth + 1);
  const parsed = rgba(value);
  return parsed && parsed[3] >= 1 ? parsed : null;
}

/** Fast, bounded DOM review. It reports measurable issues rather than a full accessibility certification. */
export function auditArtboardDocument(doc: Document | null, html: string, tokens: DesignTokens): DesignAudit {
  const view = safeDefaultView(doc);
  const docEl = doc ? safeDocumentElement(doc) : null;
  const body = doc ? safeDocumentBody(doc) : null;
  const nodes: HTMLElement[] = [];
  const cssLimit = 512 * 1024;
  let inlineCss = '', authorCss = '', nodeCount = 0;
  const collectInlineStyle = (element: Element | null) => {
    if (!element || inlineCss.length >= cssLimit) return;
    const style = safeElementGetAttribute(element, 'style');
    if (style !== null) inlineCss += style.slice(0, cssLimit - inlineCss.length - 1) + '\n';
  };
  if (doc) {
    collectInlineStyle(docEl);
    collectInlineStyle(body);
    if (body) {
      const walker = Document.prototype.createTreeWalker.call(doc, body, NodeFilter.SHOW_ELEMENT);
      while (nodes.length < 2500) {
        const node = walker.nextNode() as HTMLElement | null;
        if (!node) break;
        nodes.push(node);
        collectInlineStyle(node);
      }
    }
    nodeCount = nodes.length;
    const styleElements = safeQuerySelectorAll(doc, 'style');
    let authorStyles = 0;
    // Bound skipped token sheets too. The injected sheet does not count toward the author limit.
    for (let index = 0; index < 128 && index < styleElements.length && authorStyles < 64 && authorCss.length < cssLimit; index++) {
      const style = styleElements[index];
      if (safeElementHasAttribute(style, 'data-pandacode-tokens') || safeElementHasAttribute(style, 'data-pandacode-viewport') || safeElementHasAttribute(style, 'data-pandacode-color-scheme')) continue;
      authorStyles++;
      authorCss += safeNodeTextContent(style).slice(0, cssLimit - authorCss.length - 1) + '\n';
    }
  } else {
    // Headless static scan (e.g. preview-design.ts in Node tests where DOMParser is unavailable).
    let authorStyles = 0, scannedStyles = 0;
    for (const token of htmlTokens(html)) {
      if (token.name === undefined || token.closing) continue;
      if (nodeCount < 2500) nodeCount++;
      const inline = token.attrs.get('style');
      if (inline !== undefined && inlineCss.length < cssLimit) {
        inlineCss += decodeHtmlEntities(inline).slice(0, cssLimit - inlineCss.length - 1) + '\n';
      }
      if (token.name === 'style' && token.raw && scannedStyles < 128 && authorStyles < 64 && authorCss.length < cssLimit) {
        scannedStyles++;
        if (token.attrs.has('data-pandacode-tokens') || token.attrs.has('data-pandacode-viewport') || token.attrs.has('data-pandacode-color-scheme')) continue;
        authorStyles++;
        authorCss += html.slice(token.end, token.raw.end).slice(0, cssLimit - authorCss.length - 1) + '\n';
      }
    }
  }
  const { literals, references, hardcodedColors } = scanAuditCss(authorCss + inlineCss);
  const tokenAdherence = Math.round(references / Math.max(1, references + literals) * 100);
  const contrastIssues: DesignAudit['contrastIssues'] = [], warnings: string[] = [];
  if (view && docEl && safeElementMetric(docEl, 'scrollWidth') > safeElementMetric(docEl, 'clientWidth') + 1) warnings.push('Horizontal overflow: content extends beyond the artboard.');
  const styles = new WeakMap<Element, CSSStyleDeclaration>();
  type Background = { bg: Rgba; uncertain: boolean; effects: boolean; hidden: boolean };
  const backgrounds = new WeakMap<Element, Background>();
  function styleOf(node: Element): CSSStyleDeclaration {
    let style = styles.get(node);
    if (!style) {
      style = view!.getComputedStyle(node);
      styles.set(node, style);
    }
    return style;
  }
  function backgroundOf(node: Element): Background {
    const unresolved: Element[] = [];
    let resolved: Background = { bg: [255, 255, 255, 1], uncertain: false, effects: false, hidden: false };
    for (let el: Element | null = node; el; el = safeParentElement(el)) {
      const cached = backgrounds.get(el);
      if (cached) { resolved = cached; break; }
      unresolved.push(el);
    }
    for (const element of unresolved.reverse()) {
      const style = styleOf(element), color = rgba(style.backgroundColor), opacity = Number(style.opacity);
      resolved = {
        bg: color ? over(color, resolved.bg) : resolved.bg,
        uncertain: !color || style.backgroundImage !== 'none' || (color[3] < 1 && resolved.uncertain),
        effects: resolved.effects || style.filter !== 'none' || opacity < 1,
        hidden: resolved.hidden || opacity === 0,
      };
      backgrounds.set(element, resolved);
    }
    return resolved;
  }
  let clipped = 0, unmeasuredContrast = 0;
  if (view && body) {
    const childNodesGet = protoDescriptor(Node.prototype, 'childNodes')?.get;
    const nodeTypeGet = protoDescriptor(Node.prototype, 'nodeType')?.get;
    const theme = (docEl && safeElementGetAttribute(docEl, 'data-theme')) ?? 'light';
    for (const node of [body, ...nodes]) {
      const tag = safeElementTagName(node), input = node as HTMLInputElement;
      const inputType = tag === 'INPUT' ? (safeElementGetAttribute(node, 'type') ?? 'text').toLowerCase() : '';
      const inputText = tag === 'INPUT' && ['text', 'search', 'email', 'url', 'number', 'password', 'button', 'submit'].includes(inputType);
      const control = inputText || tag === 'TEXTAREA' || tag === 'SELECT';
      const inputVal = inputText || tag === 'TEXTAREA' ? (typeof input.value === 'string' ? input.value : '') : '';
      const inputPlaceholder = inputText || tag === 'TEXTAREA' ? (safeElementGetAttribute(node, 'placeholder') ?? '') : '';
      const placeholder = (inputText || tag === 'TEXTAREA') && !inputVal && !!inputPlaceholder.trim();
      const childList = (childNodesGet?.call(node) as NodeListOf<ChildNode> | undefined) ?? [];
      const hasText = control ? (tag === 'SELECT' ? !!(node as HTMLSelectElement).selectedOptions?.[0]?.textContent?.trim() : !!inputVal.trim() || placeholder)
        : Array.from(childList).some(n => nodeTypeGet?.call(n) === 3 && safeNodeTextContent(n).trim());
      if (!hasText || Element.prototype.closest.call(node, 'option,optgroup')) continue;
      const box = Element.prototype.getBoundingClientRect.call(node), style = styleOf(node);
      if (!box.width || !box.height || style.visibility === 'hidden' || style.display === 'none') continue;
      const { bg, uncertain, effects, hidden } = backgroundOf(node);
      if (hidden) continue;
      if ((style.overflowX === 'hidden' || style.overflowY === 'hidden' || style.overflow === 'clip') && (safeElementMetric(node, 'scrollWidth') > safeElementMetric(node, 'clientWidth') + 1 || safeElementMetric(node, 'scrollHeight') > safeElementMetric(node, 'clientHeight') + 1)) clipped++;
      const textStyle = placeholder ? view.getComputedStyle(node, '::placeholder') : style;
      const fg = rgba(textStyle.color);
      if (uncertain || effects || !fg) { unmeasuredContrast++; continue; }
      const ink: Rgba = placeholder ? [fg[0], fg[1], fg[2], fg[3] * Number(textStyle.opacity)] : fg;
      const required = parseFloat(style.fontSize) >= 24 || (parseFloat(style.fontSize) >= 18.66 && Number(style.fontWeight) >= 700) ? 3 : 4.5;
      const measured = ratio(ink, bg);
      const id = safeNodeId(safeElementGetAttribute(node, 'id'));
      if (measured < required && contrastIssues.length < 30) contrastIssues.push({ pair: `${tag.toLowerCase()}${id ? '#' + id : ''}: ${textStyle.color} on rgb(${bg.slice(0, 3).map(Math.round).join(', ')})`, ratio: Math.round(measured * 100) / 100, theme, required });
    }
  } else if (tokens?.colors) {
    // Static token-pair contrast check matching native `src-tauri/src/design_audit/mod.rs` when no live view exists.
    for (const theme of ['light', 'dark'] as const) {
      const map = tokens.colors[theme];
      if (!map) continue;
      const fgKey = lookupColorToken(map, 'text') !== undefined ? 'text' : lookupColorToken(map, 'ink') !== undefined ? 'ink' : 'text';
      const mutedKey = lookupColorToken(map, 'textMuted') !== undefined ? 'textMuted' : lookupColorToken(map, 'inkMuted') !== undefined ? 'inkMuted' : 'textMuted';
      const pairs: readonly [string, string][] = [[fgKey, 'bg'], [fgKey, 'surface'], [mutedKey, 'bg'], [mutedKey, 'surface'], ['onAccent', 'accent']];
      for (const [fg, bg] of pairs) {
        if (lookupColorToken(map, fg) === undefined || lookupColorToken(map, bg) === undefined) continue;
        const a = resolveStaticTokenColor(map, fg), b = resolveStaticTokenColor(map, bg);
        if (!a || !b) {
          warnings.push(`Cannot evaluate ${theme} ${fg}/${bg}: use opaque, resolvable color tokens.`);
          continue;
        }
        const measured = ratio(a, b);
        if (measured < 4.5 && contrastIssues.length < 30) {
          contrastIssues.push({ pair: `${fg}/${bg}`, ratio: Math.round(measured * 100) / 100, theme, required: 4.5 });
        }
      }
    }
  }
  if (clipped) warnings.push(`${clipped} text element${clipped === 1 ? '' : 's'} may be clipped.`);
  if (unmeasuredContrast) warnings.push(`Could not measure contrast for ${unmeasuredContrast} text element${unmeasuredContrast === 1 ? '' : 's'} with complex backgrounds, effects, or colors.`);
  const effectiveWidth = view ? safeElementMetric(docEl, 'clientWidth') : artboardWidth(html);
  if (!html.includes('viewport') && effectiveWidth < 500) warnings.push('Add viewport metadata for a responsive mobile implementation.');
  return { artboard: '', score: Math.max(0, Math.round(100 - (100 - tokenAdherence) * .3 - Math.min(40, contrastIssues.length * 8) - Math.min(30, warnings.length * 10))), tokenAdherence, hardcodedColors, contrastIssues, warnings, nodeCount };
}

export type LayerKind = 'text' | 'frame' | 'action' | 'media';
export type SemanticNode = { element: Element; tag: string; label: string; depth: number; kind: LayerKind; hasChildren: boolean };
const INLINE = /^(SPAN|I|B|EM|STRONG|SMALL|SUB|SUP|U|S|MARK|ABBR|CITE|CODE|KBD|Q|TIME|BR|WBR)$/;
const MEDIA = /^(img|svg|picture|video|canvas|iframe|audio)$/i;
const TEXT = /^(H[1-6]|P|LABEL|BLOCKQUOTE|LI|DT|DD|FIGCAPTION|LEGEND|CAPTION|TH|TD|PRE)$/;
const KIND_NAMES: Record<LayerKind, string> = { text: 'Text', frame: 'Frame', action: 'Action', media: 'Image' };
/** Designer-facing layers: every row has a name, decorative inline wrappers fold away, and SVG internals stay inside their icon. */
export function buildSemanticTree(doc: Document): SemanticNode[] {
  const nodes: SemanticNode[] = [];
  const childNodesGet = protoDescriptor(Node.prototype, 'childNodes')?.get;
  const nodeTypeGet = protoDescriptor(Node.prototype, 'nodeType')?.get;
  const ownText = (el: Element) => Array.from((childNodesGet?.call(el) as NodeListOf<ChildNode> | undefined) ?? []).filter(n => nodeTypeGet?.call(n) === 3).map(n => safeNodeTextContent(n)).join(' ').replace(/\s+/g, ' ').trim();
  const kindOf = (el: Element): LayerKind => {
    const tag = safeElementTagName(el);
    return /^(A|BUTTON|INPUT|SELECT|TEXTAREA|SUMMARY)$/.test(tag) || safeElementGetAttribute(el, 'role') === 'button' ? 'action' : MEDIA.test(tag) ? 'media' : TEXT.test(tag) || INLINE.test(tag) || (!safeElementChildren(el).length && ownText(el)) ? 'text' : 'frame';
  };
  const visible = (el: Element): Element[] => [...safeElementChildren(el)].filter(c => !/^(SCRIPT|STYLE|LINK|META|NOSCRIPT|TEMPLATE|BR|WBR)$/.test(safeElementTagName(c)));
  function walk(element: Element, depth: number): void {
    if (nodes.length >= 300) return;
    const rawTag = safeElementTagName(element);
    const children = MEDIA.test(rawTag) ? [] : visible(element);
    const text = ownText(element), named = safeElementGetAttribute(element, 'aria-label') || safeElementGetAttribute(element, 'alt') || safeElementGetAttribute(element, 'title');
    const id = safeElementGetAttribute(element, 'id') ?? '';
    // An inline wrapper with no name of its own is styling, not structure: fold it or drop it.
    if (INLINE.test(rawTag) && !named && !id && !text) { for (const child of children) walk(child, depth); return; }
    const cls = (safeElementGetAttribute(element, 'class') ?? '').trim().split(/\s+/)[0] ?? '';
    const kind = kindOf(element);
    const label = (named || text || (id ? `#${id}` : '') || (cls ? `.${cls}` : '') || (kind === 'frame' ? '' : safeNodeTextContent(element).replace(/\s+/g, ' ').trim()) || (rawTag === 'BODY' ? 'Page' : kind === 'frame' && rawTag !== 'DIV' ? rawTag[0] + rawTag.slice(1).toLowerCase() : KIND_NAMES[kind])).slice(0, 60);
    const index = nodes.push({ element, tag: rawTag.toLowerCase(), label, depth, kind, hasChildren: false }) - 1;
    for (const child of children) walk(child, depth + 1);
    nodes[index].hasChildren = nodes.length > index + 1 && nodes[index + 1].depth > depth;
  }
  const body = safeDocumentBody(doc);
  if (body) walk(body, 0);
  return nodes;
}
