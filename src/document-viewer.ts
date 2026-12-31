import { escape, icon, markdown, markdownCache, markdownHtml, syncCodeScrollIn, unobserveCodeScrollIn } from './dom';
import { ADMONITIONS } from './admonitions';
import { captureFileLinkContext, decorateFileLinks, workspaceImagePath } from './file-links';
import { reducedMotion, trackSegment } from './motion';

export type DocumentView = 'rendered' | 'raw';
/** Reads a workspace image (path from the workspace root) as a data: URL. */
export type ImageLoader = (path: string) => Promise<string>;
export type Kind = 'markdown' | 'text' | 'code';

const LINE_LIMIT = 2000;
const WORDS_PER_MINUTE = 230;
const MARKDOWN = /\.(md|markdown|mdx)$/i;
const TEXT = /\.(txt|text|rst|adoc|asciidoc|org)$/i;
const README_LIKE = /^(readme|changelog|changes|contributing|license|licence|authors|notice|copying|todo|history)$/i;

// Session memory: the chosen view per kind of file, and the soft-wrap choice per kind.
const views = new Map<Kind, DocumentView>();
const wraps = new Map<Kind, boolean>();

/** How a file reads: prose (`markdown`, `text`) opens in the reader first, `code` in the editor — the file tabs share
 *  this classification for their editing default (file-tabs.ts). */
export function kindOf(path: string): Kind {
  const name = path.split('/').pop() ?? '';
  if (MARKDOWN.test(name) || README_LIKE.test(name)) return 'markdown';
  return TEXT.test(name) ? 'text' : 'code';
}

/** Lets an agent (or a caller) choose how the next prose file opens. Code files have one view. */
export function setDocumentView(path: string, view: DocumentView): void {
  const kind = kindOf(path);
  if (kind !== 'code') views.set(kind, view);
}

function stats(content: string): string {
  const words = content.match(/\S+/g)?.length ?? 0;
  const minutes = Math.max(1, Math.round(words / WORDS_PER_MINUTE));
  return `${words.toLocaleString()} word${words === 1 ? '' : 's'} · ${minutes} min read`;
}

function codeLines(content: string): string {
  const lines = content.split('\n', LINE_LIMIT).map((line, i) => `<div class="code-line"><span class="line-number">${i + 1}</span><code>${escape(line) || ' '}</code></div>`).join('');
  const capped = content.split('\n', LINE_LIMIT + 1).length > LINE_LIMIT;
  return `<div class="code-preview">${lines}</div>${capped ? '<div class="inspector-hint">Preview limited to 2,000 lines.</div>' : ''}`;
}

function paragraphs(content: string): string {
  return content.split(/\n\s*\n/).filter(part => part.trim()).map(part => `<p>${escape(part.trim())}</p>`).join('');
}

// READMEs often open with raw HTML (centered banners, <img> tags) that the transcript's
// Markdown engine keeps as text; those documents render as GitHub does instead.
const RAW_HTML = /<\/?(?:div|p|img|picture|br|a|h[1-6]|details|table|span|sup|sub|center)\b[^>]*>/i;
// HTML shown as an example inside code is not the document's own markup.
const withoutCode = (content: string) => content.replace(/^ {0,3}(`{3,}|~{3,})[\s\S]*?^ {0,3}\1/gm, '').replace(/`[^`\n]*`/g, '');
let purifier: Promise<(html: string) => string> | undefined;
function sanitizer(): Promise<(html: string) => string> {
  purifier ??= import('dompurify').then(({ default: createPurify }) => {
    const purify = createPurify(window);
    // Nothing loads from the document's own src: workspace images are read through the
    // app and remote ones are never fetched, so the address moves aside before insertion.
    purify.addHook('afterSanitizeAttributes', node => {
      if (node.nodeName !== 'IMG') return;
      const element = node as Element;
      element.setAttribute('data-src', element.getAttribute('src') ?? '');
      element.removeAttribute('src');
    });
    // HTML only (no SVG or MathML, whose url() references fetch), no app classes, no download links.
    return (html: string) => purify.sanitize(html, { USE_PROFILES: { html: true }, ALLOW_DATA_ATTR: false, FORBID_TAGS: ['style', 'source', 'iframe', 'form', 'input', 'button', 'textarea', 'select', 'option', 'video', 'audio'], FORBID_ATTR: ['style', 'id', 'name', 'class', 'srcset', 'background', 'download'] });
  });
  return purifier;
}

const ADMONITION_TAG = /^\s*\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\][ \t]*\r?\n/i;
const ADMONITION_BR = /^\s*\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\][ \t]*$/i;

function promoteTaskLists(root: HTMLElement, token: string): void {
  const re = new RegExp(`^\\s*${token}([01])X ?`);
  const lists = new Set<HTMLElement>();
  for (const li of root.querySelectorAll<HTMLLIElement>('li')) {
    let first: ChildNode | null = li.firstChild;
    while (first && first.nodeType === Node.TEXT_NODE && !(first.textContent ?? '').trim()) first = first.nextSibling;
    const container = first instanceof HTMLParagraphElement ? first : li;
    let textNode: ChildNode | null = container.firstChild;
    while (textNode && textNode.nodeType === Node.TEXT_NODE && !(textNode.textContent ?? '').trim()) textNode = textNode.nextSibling;
    if (!textNode || textNode.nodeType !== Node.TEXT_NODE) continue;
    const match = re.exec(textNode.textContent ?? '');
    if (!match) continue;
    const done = match[1] === '1';
    textNode.textContent = (textNode.textContent ?? '').slice(match[0].length);
    if (!textNode.textContent) textNode.remove();
    li.classList.add('md-task');
    if (done) li.classList.add('md-task-done');
    const list = li.parentElement;
    if (list && (list.tagName === 'UL' || list.tagName === 'OL')) lists.add(list);
    const box = document.createElement('span');
    box.className = 'md-checkbox';
    box.setAttribute('role', 'img');
    box.setAttribute('aria-label', done ? 'Done' : 'Not done');
    li.prepend(box);
  }
  for (const list of lists) {
    const items = [...list.children].filter(child => child.tagName === 'LI');
    if (items.length && items.every(item => item.classList.contains('md-task'))) list.classList.add('md-task-list');
  }
}

function promoteAdmonitions(root: HTMLElement): void {
  for (const blockquote of [...root.querySelectorAll('blockquote')].reverse()) {
    if (blockquote.hasAttribute('cite')) continue;
    const first = blockquote.firstElementChild;
    if (!first || first.tagName !== 'P') continue;
    const head = first.firstChild;
    if (!head || head.nodeType !== Node.TEXT_NODE) continue;
    const text = head.textContent ?? '';
    let match = ADMONITION_TAG.exec(text);
    let next: ChildNode | null = head.nextSibling;
    while (next?.nodeType === Node.TEXT_NODE && !(next.textContent ?? '').trim()) next = next.nextSibling;
    let removeBr = false;
    if (!match && (!next || next.nodeName === 'BR')) {
      match = ADMONITION_BR.exec(text);
      removeBr = Boolean(match && next?.nodeName === 'BR');
    }
    if (!match) continue;
    const type = match[1].toLowerCase();
    const label = ADMONITIONS[type];
    if (!label) continue;
    if (removeBr) {
      next?.remove();
      head.remove();
    } else {
      const rest = text.slice(match[0].length);
      if (rest) head.textContent = rest;
      else head.remove();
      if (!rest.trim()) {
        let leading: ChildNode | null = first.firstChild;
        while (leading?.nodeType === Node.TEXT_NODE && !(leading.textContent ?? '').trim()) {
          const next: ChildNode | null = leading.nextSibling;
          leading.remove();
          leading = next;
        }
        if (leading?.nodeName === 'BR') {
          const next = leading.nextSibling;
          leading.remove();
          if (next?.nodeType === Node.TEXT_NODE && !(next.textContent ?? '').trim()) next.remove();
        }
      }
    }
    if (!first.childNodes.length || (first.childNodes.length === 1 && first.firstChild?.nodeType === Node.TEXT_NODE && !(first.firstChild.textContent ?? '').trim())) {
      first.remove();
    }
    const aside = document.createElement('aside');
    aside.className = `md-admonition md-admonition-${type}`;
    aside.setAttribute('role', 'note');
    const title = document.createElement('p');
    title.className = 'md-admonition-title';
    title.textContent = label;
    aside.append(title, ...blockquote.childNodes);
    blockquote.replaceWith(aside);
  }
}

function promoteTableHeaders(root: ParentNode): void {
  for (const table of root.querySelectorAll('table')) {
    if (table.querySelector(':scope > thead')) continue;
    const bodies = table.querySelectorAll(':scope > tbody');
    if (bodies.length !== 1) continue;
    const tbody = bodies[0];
    const row = tbody?.querySelector(':scope > tr');
    if (!tbody || !row) continue;
    const cells = [...row.children];
    if (!cells.length || !cells.every(cell => {
      const span = cell.getAttribute('rowspan');
      if (span !== null && (Number(span) === 0 || Number(span) > 1)) return false;
      return cell.tagName === 'TH' && ['', 'col', 'colgroup'].includes((cell.getAttribute('scope') ?? '').trim().toLowerCase());
    })) continue;
    const thead = document.createElement('thead');
    thead.append(row);
    tbody.before(thead);
    if (!tbody.children.length) tbody.remove();
  }
}

async function renderHtmlDocument(reader: HTMLElement, path: string, content: string, image?: ImageLoader): Promise<void> {
  const [{ Marked }, sanitize] = await Promise.all([import('marked'), sanitizer()]);
  const token = `PANDACODETASK${Math.random().toString(36).slice(2)}T`;
  const parser = new Marked({ renderer: { checkbox: ({ checked }) => `${token}${checked ? '1' : '0'}X ` } });
  const html = sanitize(await parser.parse(content));
  if (!reader.isConnected) return;
  const template = document.createElement('template');
  template.innerHTML = html;
  promoteTableHeaders(template.content);
  linkDocAnchors(template.content);
  captureFileLinkContext(reader);
  unobserveCodeScrollIn(reader);
  reader.replaceChildren(template.content);
  promoteTaskLists(reader, token);
  promoteAdmonitions(reader);
  for (const img of reader.querySelectorAll<HTMLImageElement>('img[data-src]')) {
    const src = img.dataset.src ?? '';
    img.removeAttribute('data-src');
    const local = workspaceImagePath(src, path), label = img.alt || 'Image';
    if (/^data:image\//i.test(src)) img.src = src;
    else if (local && image) image(local).then(url => { img.src = url; }, () => img.replaceWith(label));
    else if (!src || img.closest('a')) img.replaceWith(label);
    // Remote images link to their address instead, as in the transcript.
    else img.replaceWith(Object.assign(document.createElement('a'), { className: 'md-media', href: src, textContent: img.alt || 'Image' }));
  }
  decorateFileLinks(reader, reader);
  syncCodeScrollIn(reader);
}

/** GitHub-style anchor slug: lowercased, punctuation stripped, whitespace to hyphens (one per
 *  space, so `A  B` keeps both). Unicode letters, numbers, marks, underscores and hyphens
 *  survive, so non-Latin headings keep their text; a heading of pure punctuation slugs to
 *  `section` rather than nothing. */
export function slugifyHeading(text: string): string {
  const slug = text.trim().toLowerCase().replace(/[^\p{L}\p{N}\p{M}_\s-]/gu, '').replace(/\s/g, '-');
  return slug || 'section';
}

interface HeadingEntry { level: number; text: string; id: string }

const TOC_MIN_HEADINGS = 3;
// The contents card starts open while the list is scannable and collapsed above this many entries.
const TOC_OPEN_LIMIT = 8;

/** Slugs the rendered h1–h3 into stable ids — duplicates get -2/-3 suffixes in document order, an
 *  id the document carried through already wins — and returns them in document order. */
function headingEntries(reader: HTMLElement): HeadingEntry[] {
  const used = new Set<string>();
  const entries: HeadingEntry[] = [];
  for (const heading of reader.querySelectorAll('h1,h2,h3')) {
    const text = (heading.textContent ?? '').replace(/\s+/g, ' ').trim();
    const slug = heading.id || slugifyHeading(text);
    let id = slug, n = 2;
    while (used.has(id)) id = `${slug}-${n++}`;
    if (!heading.id) heading.id = id;
    used.add(id);
    if (text) entries.push({ level: Number(heading.tagName[1]), text, id });
  }
  return entries;
}

/** In-document `#anchor` links become scroll controls before file-link decoration runs:
 *  decorateFileLinks replaces every non-external anchor with inert text, because relative
 *  links must never navigate the desktop webview (file-links.ts). */
function linkDocAnchors(root: ParentNode): void {
  for (const anchor of [...root.querySelectorAll('a[href^="#"]')]) {
    const raw = (anchor.getAttribute('href') ?? '').slice(1);
    let target = raw;
    try { target = decodeURIComponent(raw); } catch { /* an escape that is not valid UTF-8 stays raw */ }
    if (!target) { anchor.replaceWith(...anchor.childNodes); continue; }
    const control = document.createElement('button');
    control.type = 'button';
    control.className = 'doc-anchor-link';
    control.dataset.docAnchor = target;
    control.append(...anchor.childNodes);
    anchor.replaceWith(control);
  }
}

/** The plain Markdown path: the shared cached pipeline (dom.ts), with anchors pre-converted,
 *  since decoration would otherwise leave the document's own links as plain spans. */
async function paintMarkdown(reader: HTMLElement, content: string, alive: () => boolean): Promise<void> {
  const html = markdownCache.get(content) ?? await markdownHtml(content);
  if (!alive() || !reader.isConnected) return;
  markdownCache.set(content, html);
  const template = document.createElement('template');
  template.innerHTML = html;
  linkDocAnchors(template.content);
  captureFileLinkContext(reader);
  reader.replaceChildren(template.content);
  decorateFileLinks(reader, reader);
}

/** Contents card below the toolbar: shown from three headings on, started open up to eight
 *  entries, collapsed above. Rebuilt on every render, so a reloaded document re-derives it. */
function buildToc(viewer: HTMLElement, reader: HTMLElement): void {
  viewer.querySelector('.doc-toc')?.remove();
  const entries = headingEntries(reader);
  if (entries.length < TOC_MIN_HEADINGS) return;
  const list = document.createElement('ol');
  for (const entry of entries) {
    const link = document.createElement('button');
    link.type = 'button';
    link.className = 'doc-toc-link';
    link.dataset.tocTarget = entry.id;
    link.textContent = entry.text;
    const item = document.createElement('li');
    item.className = `doc-toc-${entry.level}`;
    item.append(link);
    list.append(item);
  }
  const summary = document.createElement('summary');
  summary.innerHTML = `${icon('down', 'doc-toc-chev')}Contents`;
  const details = document.createElement('details');
  details.open = entries.length <= TOC_OPEN_LIMIT;
  details.append(summary, list);
  const nav = document.createElement('nav');
  nav.className = 'doc-toc';
  nav.setAttribute('aria-label', 'Contents');
  nav.append(details);
  viewer.querySelector('.doc-toolbar')?.after(nav);
}

function toolbar(kind: Kind, view: DocumentView, wrap: boolean, content: string): string {
  const segment = (value: DocumentView, label: string) => `<button type="button" data-doc-view="${value}" aria-pressed="${view === value}">${label}</button>`;
  const toggle = kind === 'code' ? '' : `<div class="doc-view-switch" role="group" aria-label="Document view">${segment('rendered', 'Rendered')}${segment('raw', 'Raw')}</div>`;
  const words = kind === 'code' ? '' : `<span class="doc-stats">${stats(content)}</span>`;
  const wrapButton = kind !== 'code' && view === 'rendered' ? '' : `<button type="button" class="doc-wrap" data-doc-wrap aria-pressed="${wrap}">Wrap</button>`;
  return `<div class="doc-toolbar">${toggle}${words}${wrapButton}</div>`;
}

/** Renders a file into the inspector: prose as a reading column (Rendered | Raw), code with line numbers. */
export function renderDocument(host: HTMLElement, path: string, content: string, image?: ImageLoader): () => void {
  const kind = kindOf(path);
  const view = kind === 'code' ? 'raw' : views.get(kind) ?? 'rendered';
  const wrap = wraps.get(kind) ?? kind !== 'code';
  const body = kind === 'code' ? codeLines(content)
    : view === 'raw' ? `<pre class="doc-raw">${escape(content)}</pre>`
    : kind === 'text' ? `<article class="doc-reader doc-plain">${paragraphs(content)}</article>`
    : '<article class="doc-reader markdown"></article>';
  host.innerHTML = `<div class="document-viewer" data-kind="${kind}" data-view="${view}"${wrap ? ' data-wrap' : ''}>${toolbar(kind, view, wrap, content)}${body}</div>`;
  const viewer = host.firstElementChild as HTMLElement;
  let disposed = false, disposeCode = () => {}, nextCleanup = () => {};
  const cleanup = () => { disposed = true; disposeCode(); unobserveCodeScrollIn(viewer); };
  const code = viewer.querySelector<HTMLElement>('.code-preview');
  if (code) void import('./diff-viewer').then(({ mountCodeFile }) => {
    if (disposed || !code.isConnected) return;
    return mountCodeFile(code, path, content.split('\n', LINE_LIMIT).join('\n'), wrap);
  }).then(dispose => { if (dispose) { if (disposed) dispose(); else disposeCode = dispose; } }).catch(() => {});
  const reader = viewer.querySelector<HTMLElement>('.doc-reader.markdown');
  if (reader) {
    const paint = RAW_HTML.test(withoutCode(content))
      ? renderHtmlDocument(reader, path, content, image).catch(() => paintMarkdown(reader, content, () => !disposed))
      : paintMarkdown(reader, content, () => !disposed);
    // The contents card and the anchor controls follow whichever render landed.
    void paint.then(() => { if (!disposed && reader.isConnected) buildToc(viewer, reader); })
      .catch(() => { if (!disposed && reader.isConnected) reader.textContent = content; });
  }
  const raw = viewer.querySelector('pre.doc-raw');
  if (raw) syncCodeScrollIn(raw);
  const group = viewer.querySelector<HTMLElement>('.doc-view-switch');
  if (group) trackSegment(group, group.querySelector('[aria-pressed="true"]'));
  viewer.addEventListener('click', event => {
    const target = (event.target as Element).closest<HTMLElement>('[data-toc-target],[data-doc-anchor],[data-doc-view],[data-doc-wrap]');
    if (!target) return;
    const anchor = target.dataset.tocTarget ?? target.dataset.docAnchor;
    if (anchor !== undefined) {
      // A heading of this document or nothing: unknown anchors are a no-op.
      const heading = viewer.querySelector(`#${CSS.escape(anchor)}`);
      if (heading) heading.scrollIntoView({ behavior: reducedMotion() ? 'auto' : 'smooth', block: 'start' });
      return;
    }
    if (target.dataset.docView) views.set(kind, target.dataset.docView as DocumentView);
    else wraps.set(kind, !wrap);
    cleanup(); nextCleanup = renderDocument(host, path, content, image);
  });
  return () => { cleanup(); nextCleanup(); viewer.remove(); };
}
