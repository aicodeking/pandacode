import { copyToClipboard } from './clipboard.ts';
/// <reference types="vite/client" />
import css from './generative-ui.css?inline';
import typeBase from './type-base.css?inline';
import shadowBase from './shadow-base.css?inline';
import richCss from './rich-markdown.css?inline';
import boardCss from './design-board-embed.css?inline';
import { icon, scheduleUnobserveCodeScrollIn, syncCodeScrollIn, unobserveCodeScrollIn } from './dom';
import { CAPTION_MAX, disposeBoardEmbeds, OPEN_FULL_LABEL, reviveBoardEmbeds, sweepDisconnectedBoardEmbeds } from './design-board-embed';
import { stripHiddenText } from './design-studio-types';
import { GU_CONTAINERS, markTightCustom } from './generative-ui-selectors.ts';

/* Generative UI in threads. `renderMarkdown` wraps ```ui, ```chart, ```svg, ```html and ```board fences
 * in <pandacode-ui>; the fence source stays in the light DOM (so streaming reconciles and
 * morphs see plain text) and the view is drawn in a shadow root that survives them.
 * Nothing runs agent code: buttons only put a prompt in the composer for the user to send. */

let sheet: CSSStyleSheet | undefined;
let mathSheetPromise: Promise<CSSStyleSheet> | undefined;
/** One constructed sheet shared by every view; styles arrive with the element, so nothing reflows. */
export function generativeSheet(): CSSStyleSheet {
  if (!sheet) { sheet = new CSSStyleSheet(); sheet.replaceSync(`${typeBase}\n${shadowBase}\n${richCss}\n${css}\n${boardCss}`); }
  return sheet;
}
function loadKatexSheet(): Promise<CSSStyleSheet> {
  // A failed load is forgotten so the next view retries instead of reusing the rejection.
  return (mathSheetPromise ??= import('katex/dist/katex.min.css?inline').then(mod => {
    const next = new CSSStyleSheet();
    next.replaceSync(mod.default);
    return next;
  }).catch((error: unknown) => {
    mathSheetPromise = undefined;
    throw error;
  }));
}

let library: Promise<typeof import('./generative-ui-components')> | undefined;
const components = () => (library ??= import('./generative-ui-components'));

const NESTED_HOST = '.turn-card-reply,.bc-message-text,.launcher-thread-user,.md-admonition,blockquote';
const TIGHT_HOST = '.gh-job-summary,.agent-input-option,:is(.turn-card-reply,.bc-message-text,.launcher-thread-user) :is(blockquote,.md-admonition),:is(blockquote,.md-admonition) :is(blockquote,.md-admonition)';
const SHADOW_SURFACE = [...GU_CONTAINERS, '.gu-custom', '.rich-html'].join(',');

/** Dialog context crosses custom-view shadow roots just like surface nesting. */
function inDialog(el: Element): boolean {
  let node: Element | null = el;
  while (node) {
    if (node.tagName === 'DIALOG') return true;
    const root = node.getRootNode();
    node = node.parentElement ?? (root instanceof ShadowRoot ? root.host : null);
  }
  return false;
}

type HostTier = 'tight' | 'nested' | '';
function hostTier(el: Element): HostTier {
  let depth = 0;
  let cur: Element | null = el;
  while (cur) {
    if (cur.closest(TIGHT_HOST) || cur.closest('.gu-tight-host')) return 'tight';
    const root = cur.getRootNode();
    let node: Element | null = cur === el ? cur.parentElement : cur;
    while (node) {
      if (node.matches(NESTED_HOST) || node.matches(SHADOW_SURFACE)) {
        if (++depth >= 2) return 'tight';
      }
      node = node.parentElement;
    }
    cur = root instanceof ShadowRoot ? root.host : null;
  }
  return depth === 1 ? 'nested' : '';
}

function markNested(view: Element | null | undefined, tier: HostTier, dialog: boolean): void {
  if (!view) return;
  view.classList.toggle('gu-dialog-host', dialog);
  view.classList.toggle('gu-tight-host', tier === 'tight');
  view.classList.toggle('gu-nested-host', tier === 'nested');
  markTightCustom(view);
  for (const node of view.querySelectorAll('.gu-custom')) {
    node.querySelector(':scope > .gu-custom-host')?.classList.toggle('gu-tight', node.classList.contains('gu-tight'));
  }
}

function syncViewCodeScroll(root: ShadowRoot): void {
  syncCodeScrollIn(root, true);
}

class GenerativeView extends HTMLElement {
  static observedAttributes = ['class'];
  private drawn = '';
  private queued = false;
  private leaving = false;
  connectedCallback(): void {
    this.leaving = false;
    // Reattached (a transcript window or morph moved it): its board cards watch for the viewport again.
    if (this.shadowRoot) reviveBoardEmbeds(this.shadowRoot);
    this.schedule();
  }
  /** Gone from the document: free its board cards' frames and observers. A move within one task reconnects
   * before the microtask runs, so it costs nothing. */
  disconnectedCallback(): void {
    scheduleUnobserveCodeScrollIn(this.shadowRoot);
    if (this.leaving) return;
    this.leaving = true;
    queueMicrotask(() => {
      if (!this.leaving) return;
      this.leaving = false;
      if (!this.isConnected && this.shadowRoot) disposeBoardEmbeds(this.shadowRoot);
    });
  }
  attributeChangedCallback(): void { this.schedule(); }
  /** Streaming sets attributes before it updates children, so read the source a microtask later. */
  private schedule(): void {
    if (this.queued || !this.isConnected) return;
    this.queued = true;
    queueMicrotask(() => { this.queued = false; void this.draw(); });
  }
  private async draw(): Promise<void> {
    const code = this.querySelector('code');
    const kind = (code?.className.match(/language-(\w+)/)?.[1] ?? 'ui').toLowerCase();
    const source = code?.textContent ?? '';
    const pending = this.classList.contains('pending');
    const key = `${pending}\u0000${kind}\u0000${source}`;
    const tier = hostTier(this);
    if (key === this.drawn) {
      markNested(this.shadowRoot?.firstElementChild, tier, inDialog(this));
      if (this.shadowRoot && this.isConnected) syncViewCodeScroll(this.shadowRoot);
      return;
    }
    this.drawn = key;
    const root = this.shadowRoot ?? this.attachShadow({ mode: 'open' });
    root.adoptedStyleSheets = [generativeSheet()];
    if (pending) {
      disposeBoardEmbeds(root);
      const note = placeholder(kind, source);
      markNested(note, tier, inDialog(this));
      unobserveCodeScrollIn(root);
      root.replaceChildren(note);
      return;
    }
    if (!root.firstChild) {
      const note = placeholder(kind, source);
      markNested(note, tier, inDialog(this));
      root.append(note);
    }
    try {
      const view = await (await components()).renderBlock(kind, source, typeBase + shadowBase);
      // Removed while it drew: its cards are never shown. Forget the key so a reattach draws again.
      if (!this.isConnected) { disposeBoardEmbeds(view); if (this.drawn === key) this.drawn = ''; return; }
      // A newer draw won: the cards this one built are never shown, so they never hold a frame or an observer.
      if (this.drawn !== key) { disposeBoardEmbeds(view); return; }
      if (view.querySelector('.katex, .md-math, .md-math-block')) {
        try {
          const kSheet = await loadKatexSheet();
          if (!this.isConnected) { disposeBoardEmbeds(view); if (this.drawn === key) this.drawn = ''; return; }
          if (this.drawn !== key) { disposeBoardEmbeds(view); return; }
          root.adoptedStyleSheets = [kSheet, generativeSheet()];
        } catch (error) {
          // Math still renders as text without KaTeX's sheet; keep the view rather than an error note.
          if (!this.isConnected) { disposeBoardEmbeds(view); if (this.drawn === key) this.drawn = ''; return; }
          if (this.drawn !== key) { disposeBoardEmbeds(view); return; }
          console.warn('KaTeX styles could not be loaded', error);
          root.adoptedStyleSheets = [generativeSheet()];
        }
      }
      disposeBoardEmbeds(root);
      markNested(view, hostTier(this), inDialog(this));
      unobserveCodeScrollIn(root);
      root.replaceChildren(view);
      // A slow draw (over the sweep's grace) may have had its cards swept as orphans: bring them back to life.
      reviveBoardEmbeds(root);
      // Agents also write HTML and SVG as examples: the light-DOM source (slotted, not copied) is one click away.
      if (kind === 'html' || kind === 'svg') root.append(sourceToggle());
      if (this.isConnected) syncViewCodeScroll(root);
    } catch {
      // Cards built before a sibling threw never reach the document: free them now and after their grace.
      sweepDisconnectedBoardEmbeds();
      setTimeout(sweepDisconnectedBoardEmbeds, 1200);
      if (this.drawn === key) { disposeBoardEmbeds(root); unobserveCodeScrollIn(root); const note = document.createElement('p'); note.className = 'gu-error'; note.textContent = 'This view could not be shown.'; root.replaceChildren(note); }
    }
  }
}

function sourceToggle(): HTMLElement {
  const details = document.createElement('details');
  details.className = 'gu-source';
  const summary = document.createElement('summary');
  summary.setAttribute('aria-label', 'Source');
  details.append(summary, document.createElement('slot'));
  return details;
}

/** A `ui` fence whose spec is a design board (`"type": "design-board"`, or its `"board"` alias, which the finished view
 *  accepts too: generative-ui-components.ts), even while its JSON is still streaming. */
const DESIGN_BOARD_SPEC = /"type"\s*:\s*"(?:design-board|board)"/;
const DESIGN_BOARD_SPECS = /"type"\s*:\s*"(?:design-board|board)"/g;
const BOARD_TYPES = new Set(['design-board', 'board']);
/** A streaming fence's placeholder reads at most this much of its source, so a runaway fence never costs a long scan on
 *  every chunk; the finished view still parses the whole fence. */
export const MAX_PENDING_SCAN = 65_536;
const GRID_SPEC = /"type"\s*:\s*"grid"/;
const GRID_COLUMNS = /"columns"\s*:\s*(\d+)/;
/** A streaming grid draws at most this many placeholder tiles (whole rows for 1–4 columns), however many boards its
 *  partial source names, so a runaway fence never builds thousands of nodes. */
export const MAX_PENDING_TILES = 12;

type PendingShape = { board: false } | { board: true; columns: number; tiles: number; captions: (string | null)[] };

/** A JSON string body as far as it has streamed: escapes decoded, a cut-off escape at its end dropped. */
function partialJsonString(raw: string): string {
  const cut = /\\(u[0-9a-fA-F]{0,3})?$/.exec(raw);
  for (const body of cut ? [raw, raw.slice(0, cut.index)] : [raw]) {
    try { return JSON.parse(`"${body}"`) as string; } catch { /* try the trimmed body, then the raw text */ }
  }
  return raw;
}

/** Each design board object in a (possibly cut-off) fence source, in order, with its caption so far: null when it has
 *  none (yet), a string once its `caption`/`description` value has started. A small scanner rather than a regex, so a
 *  caption is credited to its own board whichever order its keys come in. `board` fences: the first object. */
export function pendingBoardCaptions(kind: string, raw: string): (string | null)[] {
  const source = raw.slice(0, MAX_PENDING_SCAN);
  const objects: { board: boolean; caption: string | null }[] = [], stack: number[] = [];
  let key: string | null = null, afterColon = false;
  for (let i = 0; i < source.length; i++) {
    const ch = source[i];
    if (ch === '"') {
      let j = i + 1;
      while (j < source.length && source[j] !== '"') j += source[j] === '\\' ? 2 : 1;
      const closed = j < source.length, value = partialJsonString(source.slice(i + 1, Math.min(j, source.length)));
      i = j;
      const top = stack.at(-1);
      if (afterColon && top !== undefined) {
        const target = objects[top];
        if (key === 'type' && closed && BOARD_TYPES.has(value)) target.board = true;
        if (key === 'caption' || key === 'description') {
          const text = stripHiddenText(value).trim().slice(0, CAPTION_MAX);
          target.caption = text || (closed ? null : '');
        }
        key = null; afterColon = false;
      } else key = value;
      continue;
    }
    if (ch === ':') afterColon = key !== null;
    else if (ch === '{') { stack.push(objects.length); objects.push({ board: false, caption: null }); key = null; afterColon = false; }
    else if (ch === '}') { stack.pop(); key = null; afterColon = false; }
    else if (ch === ',' || ch === '[' || ch === ']') { key = null; afterColon = false; }
  }
  if (kind === 'board') return [objects[0]?.caption ?? null];
  return objects.filter(object => object.board).map(object => object.caption);
}

/** The footprint a streaming fence's finished view will take, read from its partial source. */
function pendingShape(kind: string, raw: string): PendingShape {
  const source = raw.slice(0, MAX_PENDING_SCAN);
  const board = kind === 'board' || (kind === 'ui' && DESIGN_BOARD_SPEC.test(source));
  if (!board) return { board: false };
  const found = pendingBoardCaptions(kind, source);
  if (kind !== 'ui' || !GRID_SPEC.test(source)) return { board: true, columns: 1, tiles: 1, captions: [found[0] ?? null] };
  // A grid of boards: the same columns its finished view uses (generative-ui-components clamps 1–4, default 2), and one
  // tile per board seen so far, in whole rows, so the placeholder is the finished grid's height as it fills.
  const declared = Number(GRID_COLUMNS.exec(source)?.[1] ?? 2);
  const columns = Math.min(4, Math.max(1, Number.isFinite(declared) ? declared : 2));
  const boards = source.match(DESIGN_BOARD_SPECS)?.length ?? 1;
  const tiles = Math.min(MAX_PENDING_TILES, Math.ceil(boards / columns) * columns);
  return { board: true, columns, tiles, captions: Array.from({ length: tiles }, (_, i) => found[i] ?? null) };
}

/** A captioned tile's bar, built as the finished card's (same classes, so the same widths, container rules and 2-line
 *  clamp): its glyph and action laid out unseen, a preparing title, the 18px meta row and the caption as streamed so
 *  far. It settles on the finished bar's height whether the caption runs to one line or two. */
function placeholderBar(caption: string): HTMLElement {
  const bar = document.createElement('div');
  bar.className = 'gu-board-bar gu-board-placeholder';
  bar.setAttribute('aria-hidden', 'true');
  const part = (tag: string, cls: string, text = '') => { const node = document.createElement(tag); node.className = cls; node.textContent = text; return node; };
  const glyph = part('span', 'gu-board-glyph gu-board-placeholder-ghost');
  const textBox = part('span', 'gu-board-text');
  textBox.append(part('span', 'gu-board-title', 'Preparing board…'), part('span', 'gu-board-meta'), part('span', 'gu-board-caption', stripHiddenText(caption) || '\u00a0'));
  const open = part('span', 'gu-board-open gu-board-placeholder-ghost');
  const openIcon = part('span', 'gu-board-open-icon');
  openIcon.innerHTML = icon('expand');
  open.append(openIcon, part('span', 'gu-board-open-label', OPEN_FULL_LABEL));
  bar.append(glyph, textBox, open);
  return bar;
}

function placeholder(kind = 'ui', source = ''): HTMLElement {
  const shape = pendingShape(kind, source);
  const note = document.createElement('div');
  note.setAttribute('role', 'status');
  if (!shape.board) { note.className = 'gu-pending'; note.setAttribute('aria-label', 'Building view'); return note; }
  // A design board (a ```board fence or a ```ui design-board spec) holds its card's footprint while its fence
  // streams, so the reply does not jump. A grid of them holds the grid's: its columns, gap and rows of card tiles.
  note.setAttribute('aria-label', shape.tiles > 1 ? 'Preparing boards' : 'Preparing board');
  const tile = (element: HTMLElement, caption: string | null) => {
    element.classList.toggle('has-caption', caption !== null);
    if (caption !== null) element.append(placeholderBar(caption));
  };
  if (shape.columns === 1 && shape.tiles === 1) { note.className = 'gu-pending gu-pending-board'; tile(note, shape.captions[0]); return note; }
  note.className = 'gu-pending gu-pending-board-grid gu-grid';
  note.dataset.columns = String(shape.columns);
  note.style.setProperty('--gu-columns', String(shape.columns));
  for (let i = 0; i < shape.tiles; i++) {
    const cell = document.createElement('div');
    cell.className = 'gu-pending gu-pending-board gu-pending-board-tile';
    cell.setAttribute('aria-hidden', 'true');
    tile(cell, shape.captions[i]);
    note.append(cell);
  }
  // Finished views sit in a `.gu` column: the grid placeholder does too, so it lands on exactly the same box.
  const host = document.createElement('div');
  host.className = 'gu';
  host.append(note);
  return host;
}

/** Puts `text` in the composer for the user to review and send; it is never sent from here. */
export function fillComposer(text: string): boolean {
  const prompt = document.querySelector<HTMLTextAreaElement>('#prompt');
  if (!prompt || prompt.disabled) return false;
  const current = prompt.value.trimEnd();
  prompt.value = current ? `${current}\n\n${text}` : text;
  prompt.dispatchEvent(new Event('input', { bubbles: true }));
  prompt.focus();
  prompt.setSelectionRange(prompt.value.length, prompt.value.length);
  return true;
}

const COPY_STYLE = ':host{display:block;position:relative}button{position:absolute;top:6px;right:6px;display:grid;place-items:center;width:24px;height:24px;font:inherit;color:var(--muted);background:var(--panel);border:0;border-radius:var(--code-copy-radius,var(--radius-chip));padding:0;cursor:pointer;opacity:0}svg{width:14px;height:14px}:host(:hover) button,button:focus-visible{opacity:1}button:hover{color:var(--text)}button:focus-visible{outline:2px solid var(--focus);outline-offset:1px}@media (hover:none){button{opacity:1}}';

/** A code block with a copy button. The block stays in the light DOM (slotted), so app styles,
 * find-in-thread and streaming updates see it unchanged. */
class CodeBlock extends HTMLElement {
  connectedCallback(): void {
    if (this.shadowRoot) return;
    const root = this.attachShadow({ mode: 'open' });
    const style = document.createElement('style'); style.textContent = COPY_STYLE;
    const copy = document.createElement('button');
    // Icon only: no text node, so the message's text (copy, find, selection) stays the code alone.
    const show = (label: string, symbol: string) => { copy.setAttribute('aria-label', label); copy.title = label; copy.innerHTML = icon(symbol); };
    copy.type = 'button'; show('Copy code', 'copy');
    copy.addEventListener('click', () => {
      void copyToClipboard(this.querySelector('code')?.textContent ?? '')
        .then(() => show('Copied', 'check'), () => show('Copy failed', 'alert'))
        .finally(() => setTimeout(() => show('Copy code', 'copy'), 1500));
    });
    root.append(style, document.createElement('slot'), copy);
  }
}

if (typeof customElements !== 'undefined' && !customElements.get('pandacode-ui')) {
  customElements.define('pandacode-ui', GenerativeView);
  customElements.define('pandacode-code', CodeBlock);
  // Load the component library while the app is idle, before the first view needs it.
  setTimeout(() => { void components().catch(() => { library = undefined; }); }, 1500);
}
