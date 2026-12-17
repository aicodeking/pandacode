import { copyToClipboard } from './clipboard.ts';
import { t } from './i18n.ts';
/* The generative UI component library. `normalize` validates an agent's JSON spec at the
 * boundary (types, lengths, counts, depth) and is pure, so Node tests can run it; `renderBlock`
 * draws a fence's view. Interactivity is local (tabs, sort, toggles) or fills the composer;
 * nothing here executes agent code or fetches a remote URL. */

import { boardSpecFrom, galleryCheckoutReaders, OWNER_ATTRIBUTES, parseBoardSource, renderBoardEmbed, renderBoardEmbedError, type BoardEmbedSpec } from './design-board-embed.ts';
import { offlineCss, previewImageBudget, previewUrl } from './design-tokens.ts';
// Explicit .ts extension for Node's direct test import (tests/generative-ui.test.mjs).
import { markTightCustom } from './generative-ui-selectors.ts';

export const LIMITS = { source: 64 * 1024, depth: 4, nodes: 120, text: 4000, prompt: 4000, css: 16 * 1024, rows: 200, columns: 12, items: 40 } as const;

type Tone = 'info' | 'success' | 'warning' | 'danger' | 'note';
type Status = 'done' | 'active' | 'pending' | 'error' | 'skipped';
export type Action = { label: string; prompt: string; tone: 'primary' | 'secondary' | 'danger' };
type Step = { title: string; detail?: string; status: Status; time?: string };
type TreeItem = { name: string; note?: string; status?: string; children: TreeItem[] };
type Field = { name: string; label: string; type: 'text' | 'textarea' | 'number' | 'select' | 'checkbox'; options: string[]; placeholder?: string; value?: string; required: boolean };
type Panel = { label: string; body?: string; children: View[]; open?: boolean };

export type View =
  | { type: 'markdown'; text: string }
  | { type: 'callout'; tone: Tone; title?: string; body?: string }
  | { type: 'card'; title?: string; body?: string; footer?: string; actions: Action[]; children: View[] }
  | { type: 'stats'; items: { label: string; value: string; delta?: string; trend?: 'up' | 'down' | 'flat'; hint?: string; spark?: number[] }[] }
  | { type: 'table'; title?: string; columns: { label: string; align?: 'left' | 'center' | 'right' }[]; rows: string[][]; sortable: boolean }
  | { type: 'chart'; chart: 'bar' | 'line' | 'pie' | 'area' | 'sparkline'; title?: string; labels: string[]; series: { name?: string; values: number[] }[] }
  | { type: 'progress'; label?: string; value: number; max: number; note?: string }
  | { type: 'steps' | 'plan' | 'timeline'; title?: string; summary?: string; items: Step[]; actions: Action[] }
  | { type: 'checklist'; title?: string; items: { text: string; done: boolean }[] }
  | { type: 'tabs' | 'accordion'; items: Panel[] }
  | { type: 'tree'; title?: string; items: TreeItem[] }
  | { type: 'diff'; file?: string; diff: string }
  | { type: 'code'; file?: string; language?: string; code: string }
  | { type: 'terminal'; command?: string; output: string; exitCode?: number }
  | { type: 'compare'; title?: string; items: { title: string; pros: string[]; cons: string[]; verdict?: string }[] }
  | { type: 'gallery'; images: { path: string; caption?: string }[] }
  | { type: 'actions'; label?: string; buttons: Action[] }
  | { type: 'chips'; label?: string; options: Action[] }
  | { type: 'form'; title?: string; fields: Field[]; submit: string; prompt?: string }
  | { type: 'stack' | 'grid'; columns: number; children: View[] }
  | { type: 'custom'; html: string; css: string; state: Record<string, string>; height: number }
  | ({ type: 'design-board' } & ({ valid: true; board: BoardEmbedSpec } | { valid: false; error: string }))
  | { type: 'unknown'; name: string; raw: string };

export const VIEW_TYPES = ['markdown', 'callout', 'card', 'stats', 'table', 'chart', 'progress', 'steps', 'plan', 'timeline', 'checklist', 'tabs', 'accordion', 'tree', 'diff', 'code', 'terminal', 'compare', 'gallery', 'actions', 'chips', 'form', 'stack', 'grid', 'custom', 'design-board'] as const;

/* ---------- validation ---------- */

type Raw = Record<string, unknown>;
const obj = (value: unknown): Raw => (value && typeof value === 'object' && !Array.isArray(value) ? value as Raw : {});
const str = (value: unknown, max = 200): string | undefined => {
  if (typeof value === 'number' && Number.isFinite(value)) return String(value);
  return typeof value === 'string' && value.trim() ? value.slice(0, max) : undefined;
};
const list = (value: unknown, max: number = LIMITS.items): unknown[] => (Array.isArray(value) ? value.slice(0, max) : []);
const num = (value: unknown): number | undefined => { const n = typeof value === 'string' ? Number(value) : value; return typeof n === 'number' && Number.isFinite(n) ? n : undefined; };
const pick = <T extends string>(value: unknown, options: readonly T[], fallback: T): T => (options.includes(value as T) ? value as T : fallback);
const STATUS = ['done', 'active', 'pending', 'error', 'skipped'] as const;

function actions(value: unknown): Action[] {
  return list(value, 8).flatMap(entry => {
    const raw = typeof entry === 'string' ? { label: entry } : obj(entry);
    const label = str(raw.label, 60);
    return label ? [{ label, prompt: str(raw.prompt, LIMITS.prompt) ?? label, tone: pick(raw.tone ?? raw.style, ['primary', 'secondary', 'danger'] as const, 'secondary') }] : [];
  });
}
function steps(value: unknown): Step[] {
  return list(value).flatMap(entry => {
    const raw = typeof entry === 'string' ? { title: entry } : obj(entry);
    const title = str(raw.title ?? raw.text ?? raw.label, 300);
    return title ? [{ title, detail: str(raw.detail ?? raw.body, LIMITS.text), status: pick(raw.status, STATUS, 'pending'), time: str(raw.time ?? raw.date, 40) }] : [];
  });
}
function tree(value: unknown, depth: number): TreeItem[] {
  if (depth > 8) return [];
  return list(value, 100).flatMap(entry => {
    const raw = typeof entry === 'string' ? { name: entry } : obj(entry);
    const name = str(raw.name ?? raw.path, 200);
    return name ? [{ name, note: str(raw.note, 120), status: str(raw.status, 20), children: tree(raw.children, depth + 1) }] : [];
  });
}
/** Builds a tree from flat paths, so `["src/a.ts","src/b.ts"]` nests under `src`. */
export function treeFromPaths(paths: string[]): TreeItem[] {
  const root: TreeItem[] = [];
  for (const path of paths.slice(0, 200)) {
    let level = root;
    for (const part of path.split('/').filter(Boolean)) {
      let node = level.find(item => item.name === part);
      if (!node) { node = { name: part, children: [] }; level.push(node); }
      level = node.children;
    }
  }
  return root;
}

class Budget { nodes = 0; }

/** Validates one spec. Throws only for a value that is not a spec at all. */
export function normalize(value: unknown, depth = 0, budget = new Budget()): View {
  const raw = obj(value);
  const type = typeof raw.type === 'string' ? raw.type : '';
  if (!type) throw new Error(t('A view needs a "type".'));
  if (++budget.nodes > LIMITS.nodes) throw new Error(t`A view may hold at most ${LIMITS.nodes} parts.`);
  if (depth > LIMITS.depth) throw new Error(t`Views nest at most ${LIMITS.depth} deep.`);
  const children = (entries: unknown) => list(entries, 24).map(child => normalize(child, depth + 1, budget));
  const title = str(raw.title, 200);
  switch (type) {
    case 'markdown': case 'text': return { type: 'markdown', text: str(raw.text ?? raw.body, LIMITS.text) ?? '' };
    case 'callout': case 'alert': return { type: 'callout', tone: pick(raw.tone ?? raw.variant, ['info', 'success', 'warning', 'danger', 'note'] as const, 'info'), title, body: str(raw.body ?? raw.text, LIMITS.text) };
    case 'card': return { type: 'card', title, body: str(raw.body, LIMITS.text), footer: str(raw.footer, 400), actions: actions(raw.actions), children: children(raw.children) };
    case 'stats': case 'kv': return { type: 'stats', items: list(raw.items, 12).flatMap(entry => {
      const item = obj(entry), label = str(item.label ?? item.key, 80), shown = str(item.value, 80);
      if (!label || shown === undefined) return [];
      const delta = str(item.delta, 40);
      const trend = pick(item.trend, ['up', 'down', 'flat'] as const, delta?.startsWith('-') ? 'down' : delta ? 'up' : 'flat');
      const spark = list(item.spark, 60).map(num).filter((n): n is number => n !== undefined);
      return [{ label, value: shown, delta, trend, hint: str(item.hint, 120), spark: spark.length > 1 ? spark : undefined }];
    }) };
    case 'table': {
      const columns = list(raw.columns, LIMITS.columns).flatMap(entry => {
        const column = typeof entry === 'string' ? { label: entry } : obj(entry);
        const label = str(column.label ?? column.key, 80);
        return label ? [{ label, key: str(column.key, 80) ?? label, align: ['left', 'center', 'right'].includes(column.align as string) ? column.align as 'left' | 'center' | 'right' : undefined }] : [];
      });
      const rows = list(raw.rows, LIMITS.rows).map(row => Array.isArray(row)
        ? row.slice(0, columns.length).map(cell => str(cell, 400) ?? '')
        : columns.map(column => str(obj(row)[column.key], 400) ?? ''));
      if (!columns.length) throw new Error(t('A table needs "columns".'));
      return { type: 'table', title, columns: columns.map(({ label, align }) => ({ label, align })), rows, sortable: raw.sortable !== false };
    }
    case 'chart': {
      const labels = list(raw.labels, 48).map(label => str(label, 40) ?? '');
      const series = list(raw.series, 6).map(entry => { const item = obj(entry); return { name: str(item.name, 60), values: list(item.values, labels.length || 60).map(v => num(v) ?? 0) }; });
      if (!series.some(entry => entry.values.length)) throw new Error(t('A chart needs at least one series of "values".'));
      const chart = pick(raw.chart ?? raw.kind, ['bar', 'line', 'pie', 'area', 'sparkline'] as const, 'bar');
      return { type: 'chart', chart, title, labels: labels.length ? labels : series[0].values.map((_, i) => String(i + 1)), series };
    }
    case 'progress': { const max = Math.max(1, num(raw.max) ?? 100); return { type: 'progress', label: str(raw.label, 120) ?? title, value: Math.min(max, Math.max(0, num(raw.value) ?? 0)), max, note: str(raw.note, 200) }; }
    case 'steps': case 'plan': case 'timeline':
      return { type, title, summary: str(raw.summary ?? raw.body, LIMITS.text), items: steps(raw.items ?? raw.steps), actions: actions(raw.actions) };
    case 'checklist': return { type: 'checklist', title, items: list(raw.items).flatMap(entry => {
      const item = typeof entry === 'string' ? { text: entry } : obj(entry), text = str(item.text ?? item.label, 300);
      return text ? [{ text, done: item.done === true || item.checked === true }] : [];
    }) };
    case 'tabs': case 'accordion': {
      const items = list(raw.items ?? raw.tabs, 12).flatMap(entry => {
        const item = obj(entry), label = str(item.label ?? item.title, 80);
        return label ? [{ label, body: str(item.body, LIMITS.text), children: children(item.children), open: item.open === true }] : [];
      });
      if (!items.length) throw new Error(t`${type === 'tabs' ? t('Tabs need "tabs"') : t('An accordion needs "items"')} with a label.`);
      return { type, items };
    }
    case 'tree': case 'files': return { type: 'tree', title, items: Array.isArray(raw.paths) ? treeFromPaths(list(raw.paths, 200).map(path => str(path, 300) ?? '').filter(Boolean)) : tree(raw.items, 0) };
    case 'diff': return { type: 'diff', file: str(raw.file, 300), diff: str(raw.diff ?? raw.patch, 24_000) ?? '' };
    case 'code': return { type: 'code', file: str(raw.file ?? raw.filename, 300), language: str(raw.language, 30), code: str(raw.code, 24_000) ?? '' };
    case 'terminal': return { type: 'terminal', command: str(raw.command, 500), output: str(raw.output, 24_000) ?? '', exitCode: num(raw.exitCode) };
    case 'compare': case 'pros-cons': {
      const source = Array.isArray(raw.items) ? raw.items : [raw];
      const strings = (entries: unknown) => list(entries, 20).map(entry => str(entry, 300)).filter((text): text is string => Boolean(text));
      return { type: 'compare', title: Array.isArray(raw.items) ? title : undefined, items: list(source, 4).map(entry => { const item = obj(entry); return { title: str(item.title ?? item.name, 120) ?? '', pros: strings(item.pros), cons: strings(item.cons), verdict: str(item.verdict, 300) }; }) };
    }
    case 'gallery': return { type: 'gallery', images: list(raw.images, 12).flatMap(entry => {
      const item = typeof entry === 'string' ? { path: entry } : obj(entry), path = str(item.path, 400);
      return path && !/^[a-z][\w+.-]*:/i.test(path) && !path.includes('..') ? [{ path, caption: str(item.caption ?? item.alt, 160) }] : [];
    }) };
    case 'actions': case 'buttons': return { type: 'actions', label: str(raw.label, 120), buttons: actions(raw.buttons ?? raw.actions) };
    case 'chips': return { type: 'chips', label: str(raw.label, 120), options: actions(raw.options) };
    case 'followups': return { type: 'chips', label: str(raw.label, 120) ?? t('Suggested follow-ups'), options: actions(raw.items ?? raw.options) };
    case 'form': {
      const fields = list(raw.fields, 12).flatMap(entry => {
        const field = obj(entry), name = str(field.name, 40)?.replace(/[^\w-]/g, '');
        if (!name) return [];
        const options = list(field.options, 30).map(option => str(option, 120)).filter((text): text is string => Boolean(text));
        return [{ name, label: str(field.label, 120) ?? name, type: pick(field.type, ['text', 'textarea', 'number', 'select', 'checkbox'] as const, options.length ? 'select' : 'text'), options, placeholder: str(field.placeholder, 120), value: str(field.value, 400), required: field.required === true }];
      });
      if (!fields.length) throw new Error(t('A form needs "fields" with a "name".'));
      return { type: 'form', title, fields, submit: str(raw.submit, 40) ?? t('Add to prompt'), prompt: str(raw.prompt, LIMITS.prompt) };
    }
    case 'stack': case 'grid': return { type, columns: Math.min(4, Math.max(1, Math.round(num(raw.columns) ?? 2))), children: children(raw.children) };
    case 'custom': {
      const html = typeof raw.html === 'string' ? raw.html : '';
      if (!html.trim()) throw new Error(t('A custom view needs "html".'));
      if (html.length > LIMITS.source) throw new Error(t('A custom view may hold at most 64 KB of HTML.'));
      const state: Record<string, string> = {};
      for (const [key, entry] of Object.entries(obj(raw.state)).slice(0, 40)) { const text = str(entry, 400); if (/^[\w-]{1,40}$/.test(key) && text !== undefined) state[key] = text; }
      return { type: 'custom', html, css: scrubCss(typeof raw.css === 'string' ? raw.css : ''), state, height: Math.min(900, Math.max(80, num(raw.height) ?? 480)) };
    }
    case 'design-board': case 'board': {
      // Only a safe .pandacode/design name is ever read; anything else renders as an honest note.
      const parsed = boardSpecFrom(raw);
      return parsed.ok ? { type: 'design-board', valid: true, board: parsed.spec } : { type: 'design-board', valid: false, error: parsed.error };
    }
    default: return { type: 'unknown', name: type.slice(0, 40), raw: JSON.stringify(value, null, 2).slice(0, 2000) };
  }
}

/** Parses a fence's JSON and validates it. */
export function parseSpec(source: string): View {
  if (source.length > LIMITS.source) throw new Error(t('This view is larger than 64 KB.'));
  let value: unknown;
  try { value = JSON.parse(source); } catch { throw new Error(t('This view is not valid JSON.')); }
  return normalize(value);
}

const SAFE_LINK = /^(?:https?:|mailto:)/i;
const XLINK_NS = 'http://www.w3.org/1999/xlink';
const SVG_CSS_ATTRS = new Set(['style', 'fill', 'stroke', 'filter', 'clip-path', 'mask', 'mask-image', 'cursor', 'marker', 'marker-start', 'marker-mid', 'marker-end']);
const isSafeDataImage = (value: string, budget: ReturnType<typeof previewImageBudget>): boolean =>
  /^data:image\//i.test(value) && previewUrl(value, budget);
const isSafeFragment = (value: string): boolean =>
  value.startsWith('#') && value.length > 1 && previewUrl(value);

export const HOST_GUARD = ':host{position:relative!important;inset:auto!important;z-index:auto!important}';
const isCssIdentChar = (code: number): boolean =>
  (code >= 48 && code <= 57) || (code >= 65 && code <= 90) || (code >= 97 && code <= 122) || code === 45 || code === 95 || code >= 128;

const CSS_STRING_ESCAPE = /(?:[0-9a-f]{1,6}(?:\r\n|[ \t\r\n\f])?|\r\n|[\s\S])/iy;

/** A CSS string stops before a raw newline. An escape consumes its delimiter or line continuation. */
function cssStringEnd(css: string, start: number): number {
  const quote = css[start];
  let i = start + 1;
  while (i < css.length && !/[\n\r\f]/.test(css[i])) {
    const ch = css[i++];
    if (ch === quote) break;
    if (ch === '\\') {
      CSS_STRING_ESCAPE.lastIndex = i;
      if (CSS_STRING_ESCAPE.test(css)) i = CSS_STRING_ESCAPE.lastIndex;
    }
  }
  return i;
}

/** Neutralizes :host / :host(...) / :host-context(...) selectors in author CSS so shadow content cannot restyle or reposition its host. */
export function stripHostSelectors(css: string): string {
  let out = '';
  for (let i = 0; i < css.length;) {
    const ch = css[i];
    if (ch === '"' || ch === "'") {
      const end = cssStringEnd(css, i);
      out += css.slice(i, end);
      i = end;
      continue;
    }
    if (ch === ':') {
      const tail = css.slice(i + 1, i + 13).toLowerCase();
      const kw = tail.startsWith('host-context') ? 'host-context' : tail.startsWith('host') ? 'host' : '';
      if (kw && !isCssIdentChar(css.charCodeAt(i + 1 + kw.length))) {
        i += 1 + kw.length;
        if (css[i] === '(') {
          let depth = 1;
          i++;
          while (i < css.length && depth > 0) {
            const c = css[i++];
            if (c === '"' || c === "'") i = cssStringEnd(css, i - 1);
            else if (c === '(') depth++;
            else if (c === ')') depth--;
          }
        }
        out += ':not(*)';
        continue;
      }
    }
    out += ch;
    i++;
  }
  return out;
}

/** CSS for a custom view: nothing that loads a resource (remote or local) or escapes the style element. */
export function scrubCss(css: string, budget = previewImageBudget()): string {
  return stripHostSelectors(offlineCss(css.slice(0, LIMITS.css), {}, false, budget))
    .replace(/\bexpression\s*\(/gi, ' none(')
    .replace(/-moz-binding\b[^;{}]*/gi, ' none');
}

/** A form's prompt: `{name}` placeholders filled from the values, or one line per field. */
export function formPrompt(template: string | undefined, fields: { name: string; label: string }[], values: Record<string, string>): string {
  const text = template
    ? template.replace(/\{([\w-]+)\}/g, (match, name: string) => (name in values ? values[name] : match))
    : fields.map(field => `${field.label}: ${values[field.name] ?? ''}`).join('\n');
  return text.slice(0, LIMITS.prompt);
}

/** Fills `{key}` from a custom view's state. */
export const interpolate = (text: string, state: Record<string, string>) => text.replace(/\{([\w-]+)\}/g, (match, key: string) => (Object.prototype.hasOwnProperty.call(state, key) ? state[key] : match)).slice(0, LIMITS.prompt);

/* ---------- rendering ---------- */

type Props = Record<string, string | number | boolean | undefined>;
function h<K extends keyof HTMLElementTagNameMap>(tag: K, props: Props = {}, ...kids: (Node | string | undefined | false)[]): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(props)) {
    if (value === undefined || value === false) continue;
    if (name === 'class') node.className = String(value);
    else node.setAttribute(name, value === true ? '' : String(value));
  }
  for (const kid of kids) if (kid !== undefined && kid !== false) node.append(kid);
  return node;
}

/** Draws a fence: ```ui JSON, a ```board embed, or ```chart/```svg/```html through the questions' renderer.
 * baseCss carries src/type-base.css and src/shadow-base.css, passed in because this module
 * must stay importable in Node and cannot import CSS. */
export async function renderBlock(kind: string, source: string, baseCss: string): Promise<HTMLElement> {
  const host = h('div', { class: 'gu' });
  if (kind === 'mermaid') {
    // No diagram renderer ships with PandaCode: show the source, labelled and copyable.
    host.append(codeView(t('Diagram · Mermaid'), source));
    return host;
  }
  if (kind === 'board') {
    const parsed = parseBoardSource(source);
    host.append(parsed.ok ? renderBoardEmbed(parsed.spec) : renderBoardEmbedError(parsed.error));
    return host;
  }
  if (kind === 'chart' || kind === 'svg' || kind === 'html') {
    const rich = await import('./rich-markdown');
    const box = h('div', { class: 'markdown rich-markdown' });
    box.append(await rich.renderRichBlock(kind, source.slice(0, LIMITS.source)));
    host.append(box);
    return host;
  }
  if (kind !== 'ui') {
    host.append(codeView(kind, source));
    return host;
  }
  let spec: View;
  try { spec = parseSpec(source); }
  catch (error) { host.append(failure(error instanceof Error ? error.message : t('This view could not be shown.'), source)); return host; }
  host.append(await view(spec, baseCss));
  markTightCustom(host);
  if (host.querySelector('pre')) (await import('./dom')).syncCodeScrollIn(host);
  for (const node of host.querySelectorAll('.gu-custom')) {
    node.querySelector(':scope > .gu-custom-host')?.classList.toggle('gu-tight', node.classList.contains('gu-tight'));
  }
  return host;
}

function failure(message: string, source: string): HTMLElement {
  return h('div', { class: 'gu-failed' }, h('p', { class: 'gu-error' }, message), h('pre', {}, h('code', {}, source.slice(0, 4000))));
}

async function workspaceImage(gallery: HTMLElement, path: string): Promise<string> {
  const root = gallery.getRootNode();
  const host = root instanceof ShadowRoot ? root.host : undefined;
  const selector = `[${OWNER_ATTRIBUTES.session}]`;
  const owner = host?.localName === 'pandacode-ui' ? host.closest<HTMLElement>(selector) : null;
  const sessionId = owner?.getAttribute(OWNER_ATTRIBUTES.session);
  const projectId = owner?.getAttribute(OWNER_ATTRIBUTES.project);
  const checkout = owner?.getAttribute(OWNER_ATTRIBUTES.checkout);
  const readCheckout = owner && galleryCheckoutReaders.get(owner);
  if (!owner || !sessionId) throw new Error(t('No task is open.'));
  if (!projectId || !checkout || !readCheckout) throw new Error('No verified local checkout for gallery.');
  const stillOwnsGallery = () => gallery.isConnected && gallery.getRootNode() === root && host?.closest(selector) === owner
    && galleryCheckoutReaders.get(owner) === readCheckout
    && owner.getAttribute('data-local-checkout') === 'true' && owner.getAttribute(OWNER_ATTRIBUTES.session) === sessionId
    && owner.getAttribute(OWNER_ATTRIBUTES.project) === projectId && owner.getAttribute(OWNER_ATTRIBUTES.checkout) === checkout;
  if (!stillOwnsGallery()) throw new Error('Gallery owner changed.');
  const expectedCheckout = await readCheckout();
  const { call } = await import('./bridge');
  const stillOwnsCheckout = () => stillOwnsGallery() && owner.dataset.checkoutId === expectedCheckout;
  if (!expectedCheckout || !stillOwnsCheckout()) throw new Error('Gallery checkout changed.');
  const image = await call<string>('workspace_image', { projectId, sessionId, path, expectedCheckout });
  if (!stillOwnsCheckout()) throw new Error('Gallery checkout changed.');
  return image;
}

const GALLERY_TAG = 'pandacode-gallery';
interface GalleryElement extends HTMLElement { source?: string }

if (typeof customElements !== 'undefined' && !customElements.get(GALLERY_TAG)) {
  customElements.define(GALLERY_TAG, class extends HTMLElement implements GalleryElement {
    source?: string;

    connectedCallback(): void {
      // Views are built off-DOM. Mount before the renderer starts requesting workspace images.
      const source = this.source;
      if (source === undefined) return;
      this.source = undefined;
      void this.draw(source);
    }

    private async draw(source: string): Promise<void> {
      try {
        const rich = await import('./rich-markdown');
        await rich.richMarkdown(this, source, { image: path => workspaceImage(this, path) });
      } catch {
        this.replaceChildren(h('p', { class: 'gu-error' }, t('This view could not be shown.')));
      }
    }
  });
}

function sanitizeAnchor(element: Element): void {
  const rawHref = element.getAttribute('href') ?? element.getAttributeNS(XLINK_NS, 'href') ?? element.getAttribute('xlink:href');
  for (const attribute of [...element.attributes]) {
    const name = attribute.name.toLowerCase();
    if (name === 'xlink:href' || (attribute.localName.toLowerCase() === 'href' && attribute.namespaceURI)) {
      element.removeAttributeNode(attribute);
    }
  }
  const href = rawHref?.trim() ?? '';
  if (SAFE_LINK.test(href) && !/[\u0000-\u001f\u007f]/.test(href)) {
    element.setAttribute('href', href);
    element.setAttribute('target', '_blank');
    element.setAttribute('rel', 'noopener noreferrer');
  } else {
    element.removeAttribute('href');
    element.removeAttribute('target');
    element.removeAttribute('rel');
  }
}

async function md(text: string | undefined, cls = 'markdown gu-md'): Promise<HTMLElement | undefined> {
  if (!text) return undefined;
  const box = h('div', { class: cls });
  const { markdownHtml } = await import('./dom');
  box.innerHTML = await markdownHtml(text);
  for (const anchor of box.querySelectorAll('a')) sanitizeAnchor(anchor);
  return box;
}

async function fill(prompt: string): Promise<void> {
  const { fillComposer } = await import('./generative-ui');
  fillComposer(prompt);
}

function actionRow(items: Action[], cls = 'gu-actions'): HTMLElement | undefined {
  if (!items.length) return undefined;
  const row = h('div', { class: cls });
  for (const item of items) {
    const button = h('button', { type: 'button', class: `gu-button gu-${item.tone}`, title: item.prompt === item.label ? undefined : item.prompt }, item.label);
    button.addEventListener('click', () => void fill(item.prompt));
    row.append(button);
  }
  return row;
}

const heading = (text: string | undefined) => text ? h('div', { class: 'gu-title' }, text) : undefined;

async function view(spec: View, baseCss: string): Promise<HTMLElement> {
  switch (spec.type) {
    case 'markdown': return (await md(spec.text)) ?? h('div');
    case 'callout': return h('aside', { class: `gu-callout gu-tone-${spec.tone}`, role: spec.tone === 'danger' || spec.tone === 'warning' ? 'alert' : 'note' }, heading(spec.title), await md(spec.body));
    case 'card': return h('section', { class: 'gu-card' }, heading(spec.title), await md(spec.body), ...(await Promise.all(spec.children.map(child => view(child, baseCss)))), actionRow(spec.actions), spec.footer ? h('footer', { class: 'gu-footer' }, spec.footer) : undefined);
    case 'stats': return h('div', { class: 'gu-stats' }, ...spec.items.map(item => h('div', { class: 'gu-stat' },
      h('div', { class: 'gu-stat-label' }, item.label), h('div', { class: 'gu-stat-value' }, item.value),
      item.delta ? h('div', { class: `gu-delta gu-${item.trend}` }, `${item.trend === 'up' ? '▲' : item.trend === 'down' ? '▼' : '•'} ${item.delta}`) : undefined,
      item.spark ? sparkline(item.spark) : undefined,
      item.hint ? h('div', { class: 'gu-hint' }, item.hint) : undefined)));
    case 'table': return table(spec);
    case 'chart': return chart(spec);
    case 'progress': {
      const percent = Math.round((spec.value / spec.max) * 100);
      return h('div', { class: 'gu-progress' }, h('div', { class: 'gu-progress-head' }, h('span', {}, spec.label ?? t('Progress')), h('span', {}, `${percent}%`)),
        h('div', { class: 'gu-bar', role: 'progressbar', 'aria-valuemin': 0, 'aria-valuemax': spec.max, 'aria-valuenow': spec.value, 'aria-label': spec.label ?? t('Progress') }, h('span', { style: `width:${percent}%` })),
        spec.note ? h('div', { class: 'gu-hint' }, spec.note) : undefined);
    }
    case 'steps': case 'plan': case 'timeline': {
      const items = await Promise.all(spec.items.map(async step => h('li', { class: `gu-step gu-s-${step.status}` },
        h('span', { class: 'gu-dot', 'aria-hidden': 'true' }),
        h('div', {}, step.time ? h('div', { class: 'gu-hint' }, step.time) : undefined, h('div', { class: 'gu-step-title' }, step.title, h('span', { class: 'sr-only' }, ` (${step.status})`)), await md(step.detail, 'markdown gu-md gu-step-detail')))));
      return h('section', { class: `gu-flow gu-${spec.type}` }, heading(spec.title ?? (spec.type === 'plan' ? t('Plan') : undefined)), await md(spec.summary), h(spec.type === 'timeline' ? 'ul' : 'ol', { class: 'gu-steps' }, ...items), actionRow(spec.actions));
    }
    case 'checklist': {
      const done = spec.items.filter(item => item.done).length;
      return h('section', { class: 'gu-checklist' }, heading(spec.title ? `${spec.title} · ${done}/${spec.items.length}` : undefined),
        h('ul', {}, ...spec.items.map(item => h('li', { class: item.done ? 'gu-done' : '' }, h('span', { class: 'gu-check', role: 'img', 'aria-label': item.done ? t('Done') : t('Not done') }), item.text))));
    }
    case 'tabs': return tabs(spec.items, baseCss);
    case 'accordion': return h('div', { class: 'gu-accordion' }, ...(await Promise.all(spec.items.map(async item => h('details', { open: item.open }, h('summary', {}, item.label), h('div', { class: 'gu-panel' }, await md(item.body), ...(await Promise.all(item.children.map(child => view(child, baseCss))))))))));
    case 'tree': return h('section', { class: 'gu-tree' }, heading(spec.title), branch(spec.items, true));
    case 'diff': return h('figure', { class: 'gu-code gu-diff' }, codeHead(spec.file, spec.diff), h('pre', {}, ...spec.diff.split('\n').slice(0, 600).map(line =>
      h('span', { class: line.startsWith('+') && !line.startsWith('+++') ? 'gu-add' : line.startsWith('-') && !line.startsWith('---') ? 'gu-del' : line.startsWith('@@') ? 'gu-hunk' : '' }, `${line}\n`))));
    case 'code': return codeView(spec.file ?? spec.language, spec.code);
    case 'terminal': return h('figure', { class: 'gu-code gu-terminal' }, codeHead(spec.exitCode === undefined ? t('Terminal') : t`Exit ${spec.exitCode}`, spec.output),
      h('pre', {}, spec.command ? h('span', { class: 'gu-command' }, `$ ${spec.command}\n`) : undefined, spec.output));
    case 'compare': return h('section', {}, heading(spec.title), h('div', { class: 'gu-compare' }, ...spec.items.map(item => h('div', { class: 'gu-card' }, heading(item.title),
      item.pros.length ? h('ul', { class: 'gu-pros', 'aria-label': t('Pros') }, ...item.pros.map(text => h('li', {}, text))) : undefined,
      item.cons.length ? h('ul', { class: 'gu-cons', 'aria-label': t('Cons') }, ...item.cons.map(text => h('li', {}, text))) : undefined,
      item.verdict ? h('footer', { class: 'gu-footer' }, item.verdict) : undefined))));
    case 'gallery': {
      const box = document.createElement(GALLERY_TAG) as GalleryElement;
      box.className = 'gu-gallery';
      box.style.display = 'block';
      box.source = spec.images.map(image => `![${(image.caption ?? '').replace(/[[\]\n]/g, ' ')}](<${image.path}>)`).join(' ');
      return box;
    }
    case 'actions': return h('div', {}, spec.label ? h('div', { class: 'gu-hint' }, spec.label) : undefined, actionRow(spec.buttons));
    case 'chips': return h('div', {}, spec.label ? h('div', { class: 'gu-hint' }, spec.label) : undefined, actionRow(spec.options, 'gu-actions gu-chips'));
    case 'form': return form(spec);
    case 'stack': case 'grid': return h('div', { class: `gu-${spec.type}`, style: spec.type === 'grid' ? `--gu-columns:${spec.columns}` : undefined }, ...(await Promise.all(spec.children.map(child => view(child, baseCss)))));
    case 'custom': return custom(spec, baseCss);
    case 'design-board': return spec.valid ? renderBoardEmbed(spec.board) : renderBoardEmbedError(spec.error);
    case 'unknown': return h('div', { class: 'gu-failed' }, h('p', { class: 'gu-error' }, t`PandaCode has no “${spec.name}” view. Showing its data instead.`), h('pre', {}, h('code', {}, spec.raw)));
  }
}

const codeView = (label: string | undefined, code: string) => h('figure', { class: 'gu-code' }, codeHead(label, code), h('pre', {}, h('code', {}, code)));

function codeHead(label: string | undefined, text: string): HTMLElement {
  const copy = h('button', { type: 'button', class: 'gu-copy', 'aria-label': t`Copy ${label ?? t('code')}` }, t('Copy'));
  copy.addEventListener('click', () => void copyToClipboard(text).then(() => { copy.textContent = t('Copied'); }, () => { copy.textContent = t('Copy failed'); }));
  return h('figcaption', { class: 'gu-code-head' }, h('span', {}, label ?? ''), copy);
}

function branch(items: TreeItem[], top = false): HTMLElement {
  return h('ul', { role: top ? 'tree' : 'group' }, ...items.map(item => h('li', { role: 'treeitem', class: item.children.length ? 'gu-folder' : 'gu-file' },
    h('span', { class: `gu-name${item.status ? ` gu-t-${item.status.toLowerCase()}` : ''}` }, item.name), item.status ? h('span', { class: 'gu-badge' }, item.status) : undefined,
    item.note ? h('span', { class: 'gu-hint' }, ` ${item.note}`) : undefined, item.children.length ? branch(item.children) : undefined)));
}

function table(spec: Extract<View, { type: 'table' }>): HTMLElement {
  const body = h('tbody');
  const rows = spec.rows.map(cells => h('tr', {}, ...spec.columns.map((column, i) => h('td', { class: column.align ? `gu-${column.align}` : undefined }, cells[i] ?? ''))));
  body.append(...rows);
  const head = h('tr');
  spec.columns.forEach((column, index) => {
    const cell = h('th', { scope: 'col', class: column.align ? `gu-${column.align}` : undefined });
    if (!spec.sortable) { cell.textContent = column.label; head.append(cell); return; }
    const sort = h('button', { type: 'button', class: 'gu-sort' }, column.label);
    sort.addEventListener('click', () => {
      const ascending = cell.getAttribute('aria-sort') !== 'ascending';
      for (const other of head.children) other.removeAttribute('aria-sort');
      cell.setAttribute('aria-sort', ascending ? 'ascending' : 'descending');
      const key = (row: HTMLTableRowElement) => row.cells[index]?.textContent ?? '';
      const sorted = [...body.rows].sort((a, b) => {
        const x = key(a), y = key(b), nx = Number(x.replace(/[,%$]/g, '')), ny = Number(y.replace(/[,%$]/g, ''));
        const order = x.trim() && y.trim() && Number.isFinite(nx) && Number.isFinite(ny) ? nx - ny : x.localeCompare(y, undefined, { numeric: true });
        return ascending ? order : -order;
      });
      body.append(...sorted);
    });
    cell.append(sort); head.append(cell);
  });
  return h('figure', { class: 'gu-table' }, spec.title ? h('figcaption', { class: 'gu-title' }, spec.title) : undefined, h('div', { class: 'gu-scroll' }, h('table', {}, h('thead', {}, head), body)));
}

const NS = 'http://www.w3.org/2000/svg';
function svg(tag: string, attrs: Record<string, string | number>): SVGElement {
  const node = document.createElementNS(NS, tag);
  for (const [name, value] of Object.entries(attrs)) node.setAttribute(name, String(value));
  return node;
}
function sparkline(values: number[], width = 120, height = 28): SVGElement {
  const min = Math.min(...values), span = Math.max(...values) - min || 1;
  const points = values.map((v, i) => `${(i / Math.max(1, values.length - 1)) * width},${height - 2 - ((v - min) / span) * (height - 4)}`).join(' ');
  const root = svg('svg', { viewBox: `0 0 ${width} ${height}`, class: 'gu-spark', role: 'img', 'aria-label': t`Trend from ${values[0]} to ${values[values.length - 1]}` });
  root.append(svg('polyline', { points, fill: 'none', stroke: 'var(--accent)', 'stroke-width': 2, 'stroke-linejoin': 'round', 'stroke-linecap': 'round' }));
  return root;
}

async function chart(spec: Extract<View, { type: 'chart' }>): Promise<HTMLElement> {
  if (spec.chart === 'sparkline') return h('figure', { class: 'gu-sparkline' }, spec.title ? h('figcaption', {}, spec.title) : undefined, sparkline(spec.series[0].values, 240, 48));
  const rich = await import('./rich-markdown');
  const drawn = rich.chart({ type: spec.chart === 'area' ? 'line' : spec.chart, title: spec.title, labels: spec.labels, series: spec.series });
  if (spec.chart === 'area') {
    // Fill under each line down to the plot's baseline (the line chart's bottom edge, 260 - 34).
    for (const line of drawn.querySelectorAll('polyline')) {
      const points = line.getAttribute('points') ?? '', xs = points.split(' ').map(point => point.split(',')[0]);
      line.before(svg('polygon', { points: `${xs[0]},226 ${points} ${xs[xs.length - 1]},226`, fill: line.getAttribute('stroke') ?? 'var(--accent)', 'fill-opacity': 0.18 }));
    }
  }
  return drawn;
}

let tabGroups = 0;
async function tabs(items: Panel[], baseCss: string): Promise<HTMLElement> {
  const group = ++tabGroups;
  const list = h('div', { class: 'gu-tablist', role: 'tablist' });
  const panels = await Promise.all(items.map(async (item, i) => h('div', { class: 'gu-panel', role: 'tabpanel', id: `gu-${group}-panel-${i}`, 'aria-labelledby': `gu-${group}-tab-${i}`, tabindex: 0, hidden: i > 0 }, await md(item.body), ...(await Promise.all(item.children.map(child => view(child, baseCss)))))));
  const buttons = items.map((item, i) => h('button', { type: 'button', role: 'tab', id: `gu-${group}-tab-${i}`, 'aria-controls': `gu-${group}-panel-${i}`, 'aria-selected': String(i === 0), tabindex: i === 0 ? 0 : -1 }, item.label));
  const select = (index: number) => buttons.forEach((button, i) => {
    button.setAttribute('aria-selected', String(i === index)); button.tabIndex = i === index ? 0 : -1; panels[i].hidden = i !== index;
    if (i === index) button.focus();
  });
  buttons.forEach((button, i) => {
    button.addEventListener('click', () => select(i));
    button.addEventListener('keydown', event => {
      const next = event.key === 'ArrowRight' ? i + 1 : event.key === 'ArrowLeft' ? i - 1 : event.key === 'Home' ? 0 : event.key === 'End' ? buttons.length - 1 : -2;
      if (next === -2) return;
      event.preventDefault(); select((next + buttons.length) % buttons.length);
    });
  });
  list.append(...buttons);
  return h('div', { class: 'gu-tabs' }, list, ...panels);
}

let forms = 0;
function form(spec: Extract<View, { type: 'form' }>): HTMLElement {
  const id = ++forms;
  const element = h('form', { class: 'gu-form' }, heading(spec.title));
  for (const field of spec.fields) {
    const name = `gu-${id}-${field.name}`;
    const control = field.type === 'textarea' ? h('textarea', { id: name, name: field.name, rows: 3, placeholder: field.placeholder, required: field.required })
      : field.type === 'select' ? h('select', { id: name, name: field.name, required: field.required }, ...field.options.map(option => h('option', { value: option, selected: option === field.value }, option)))
      : h('input', { id: name, name: field.name, type: field.type, placeholder: field.placeholder, required: field.required, checked: field.type === 'checkbox' && (field.value === 'true' || field.value === 'yes') });
    if (field.value && (control instanceof HTMLInputElement || control instanceof HTMLTextAreaElement) && field.type !== 'checkbox') control.value = field.value;
    element.append(h('label', { class: field.type === 'checkbox' ? 'gu-field gu-inline' : 'gu-field', for: name }, h('span', {}, field.label), control));
  }
  element.append(h('div', { class: 'gu-actions' }, h('button', { type: 'submit', class: 'gu-button gu-primary' }, spec.submit)));
  // Submitting never posts anywhere: the answers become a prompt the user reviews before sending.
  element.addEventListener('submit', event => {
    event.preventDefault();
    const values: Record<string, string> = {};
    for (const field of spec.fields) {
      const control = element.elements.namedItem(field.name);
      values[field.name] = control instanceof HTMLInputElement && control.type === 'checkbox' ? (control.checked ? 'yes' : 'no') : String((control as HTMLInputElement | null)?.value ?? '');
    }
    void fill(formPrompt(spec.prompt, spec.fields, values));
  });
  return element;
}

const CUSTOM_BASE = '*{max-width:100%}:host{overflow:auto}pre{overflow-x:auto}button{font-family:inherit;font-size:var(--type-body);font-weight:var(--weight-medium);line-height:var(--type-body-leading);color:inherit;background:var(--raised);border:0;border-radius:var(--radius-chip);padding:4px 10px;cursor:pointer}:host(.gu-tight) :is(button,input,select,textarea){border-radius:var(--radius-hair)}button:focus-visible{outline:2px solid var(--focus);outline-offset:1px}[hidden]{display:none!important}';
const TOP_LAYER_ATTRIBUTES = ['popover', 'popovertarget', 'popovertargetaction', 'command', 'commandfor', 'closedby'];

/** Sanitizes a custom view's HTML: no scripts, handlers, frames, forms or remote resources. */
async function cleanCustom(html: string): Promise<DocumentFragment> {
  const purify = (await import('dompurify')).default;
  const clean = purify.sanitize(html, {
    USE_PROFILES: { html: true, svg: true, svgFilters: true },
    FORBID_TAGS: ['script', 'style', 'form', 'input', 'textarea', 'select', 'dialog', 'iframe', 'frame', 'object', 'embed', 'link', 'meta', 'base', 'video', 'audio', 'source', 'track', 'foreignObject', 'animate', 'animateMotion', 'animateTransform', 'set'],
    FORBID_ATTR: ['srcset', 'action', 'formaction', 'background', 'ping', 'poster', 'xml:base', ...TOP_LAYER_ATTRIBUTES],
    ALLOW_DATA_ATTR: true, RETURN_DOM_FRAGMENT: true,
  });
  const budget = previewImageBudget();
  for (const element of clean.querySelectorAll('*')) {
    const tag = element.tagName.toLowerCase();
    if (tag === 'dialog') { element.remove(); continue; }
    for (const attribute of [...element.attributes]) {
      const name = attribute.name.toLowerCase(), local = attribute.localName.toLowerCase(), value = attribute.value.trim();
      if (name.startsWith('on') || name === 'xml:base' || TOP_LAYER_ATTRIBUTES.includes(local)) {
        element.removeAttributeNode(attribute);
      } else if (SVG_CSS_ATTRS.has(name)) {
        element.setAttribute(attribute.name, scrubCss(value, budget).trim());
      } else if (tag !== 'a' && (name === 'href' || name === 'xlink:href' || local === 'href')) {
        const allowed = tag === 'image' ? isSafeDataImage(value, budget)
          : tag === 'feimage' ? (isSafeFragment(value) || isSafeDataImage(value, budget))
          : isSafeFragment(value);
        if (!allowed) element.removeAttributeNode(attribute);
      } else if (name === 'src' && !isSafeDataImage(value, budget)) {
        element.removeAttributeNode(attribute);
      }
    }
    if (tag === 'a') sanitizeAnchor(element);
    if (element instanceof HTMLButtonElement) element.type = 'button';
  }
  return clean;
}

/** An agent-built view: sanitized HTML with scoped CSS in its own shadow root, plus a small
 * declarative layer — data-ui-toggle, data-ui-tab/data-ui-panel, data-ui-set, data-ui-bind,
 * data-ui-prompt — that only changes this view or fills the composer. */
async function custom(spec: Extract<View, { type: 'custom' }>, baseCss: string): Promise<HTMLElement> {
  const wrap = h('div', { class: 'gu-custom', style: `max-height:${spec.height}px;contain:layout style paint;position:relative` });
  const host = h('div', { class: 'gu-custom-host' });
  wrap.append(host);
  const root = host.attachShadow({ mode: 'open' });
  const base = document.createElement('style'); base.textContent = baseCss + CUSTOM_BASE;
  const own = document.createElement('style'); own.textContent = spec.css;
  const guard = document.createElement('style'); guard.textContent = HOST_GUARD;
  const [{ syncCodeScrollIn }, clean] = await Promise.all([import('./dom'), cleanCustom(spec.html)]);
  root.append(base, own, guard, clean);
  const state: Record<string, string> = Object.assign(Object.create(null), spec.state);
  const bind = () => { for (const node of root.querySelectorAll<HTMLElement>('[data-ui-bind]')) node.textContent = state[node.dataset.uiBind ?? ''] ?? ''; };
  const find = (selector: string) => { try { return root.querySelectorAll<HTMLElement>(selector); } catch { return []; } };
  const syncClamp = () => {
    // A view can move code across the clamp without changing the measured height of the reply.
    let reply: Element | null = null;
    for (let ancestor: Element | null = host; ancestor;) {
      reply = ancestor.closest('.turn-card-reply[data-overflow]:not([data-open])');
      if (reply) break;
      const tree = ancestor.getRootNode();
      ancestor = tree instanceof ShadowRoot ? tree.host : null;
    }
    syncCodeScrollIn(reply ?? root, true);
  };
  bind();
  const showTab = (name: string) => {
    for (const tab of root.querySelectorAll<HTMLElement>('[data-ui-tab]')) { tab.setAttribute('role', 'tab'); tab.setAttribute('aria-selected', String(tab.dataset.uiTab === name)); }
    for (const panel of root.querySelectorAll<HTMLElement>('[data-ui-panel]')) panel.hidden = panel.dataset.uiPanel !== name;
  };
  const first = root.querySelector<HTMLElement>('[data-ui-tab]')?.dataset.uiTab;
  if (first) { showTab(first); syncClamp(); }
  root.addEventListener('click', event => {
    const target = (event.target as Element | null)?.closest<HTMLElement>('[data-ui-toggle],[data-ui-tab],[data-ui-set],[data-ui-prompt]');
    if (!target) return;
    const data = target.dataset;
    if (data.uiToggle) for (const node of find(data.uiToggle)) node.hidden = !node.hidden;
    if (data.uiTab) showTab(data.uiTab);
    if (data.uiSet) {
      const at = data.uiSet.indexOf('=');
      if (at > 0) {
        state[data.uiSet.slice(0, at)] = data.uiSet.slice(at + 1).slice(0, 400);
        bind();
      }
    }
    if (data.uiToggle || data.uiTab || data.uiSet) syncClamp();
    if (data.uiPrompt) void fill(interpolate(data.uiPrompt, state));
  });
  return wrap;
}
