/* Design Studio artboard frames: the board element and its sandboxed iframe, token injection into a live frame, the
 * marks drawn over boards (comment pins, picks, selection, hover tags, measure guides), element hits, and direct edits
 * (in-place text, Quick style and the kept text draft: `createDirectEdits`). Artboards are inert sandbox documents, never executable pages. design-canvas.ts owns state. */
import { escape, icon, isImeKey } from './dom.ts';
import { errorText } from './error-text.ts';
import { isNoArtboard } from './design-errors.ts';
import { artboardViewportStyle, designSystemStyle, editArtboardSource, escapeCssIdent, injectDesignSystem, offlineCss, previewImageBudget, safeDefaultView, safeDocumentBody, safeDocumentElement, safeElementChildren, safeElementGetAttribute, safeElementMetric, safeElementStyle, safeElementTagName, safeNodeTextContent, safeOwnerDocument, safeParentElement, safeQuerySelector, safeQuerySelectorAll, setSafeNodeTextContent } from './design-tokens.ts';
import { placementFields, stripHiddenText } from './design-studio-types.ts';
import type { Artboard, ArtboardSnapshot, Bbox, BoardPlacement, BoardPlacementPatch, CommentPinRevision, DesignAudit, DesignComment } from './design-studio-types';
import { HEIGHT, WIDTH, type Point } from './design-canvas-layout.ts';
import { scoreHtml, scoreLabel } from './design-canvas-rail.ts';
import { applyPreviewColorScheme, firstScreenHeight, syncBoardFrameTheme, type BoardTheme } from './design-board-embed.ts';

export type Board = {
  name: string; size: number; modified: number; html: string; x: number; y: number; width: number; height: number; measured: boolean;
  declaredHeight?: number;
  el: HTMLElement; frame: HTMLIFrameElement; audit?: DesignAudit; staticAudit?: DesignAudit; staticAuditKey?: string;
  /** `audit` came from a live frame (else it is the source-only baseline of `baselineKey`, until the board mounts). */
  auditLive?: boolean; baselineKey?: string;
  /** Resource budget left after checking the artboard's own HTML and CSS. Token updates share it. */
  tokenBudget?: ReturnType<typeof previewImageBudget>;
  explicitTheme?: BoardTheme; sourceTheme?: BoardTheme; computedTheme?: BoardTheme; themeChecked?: boolean;
};
export type Pick = { artboard: string; selector: string; bbox: Bbox };
export type Selection = Pick & { element: HTMLElement };
export type TextDraft = { artboard: string; selector: string; text: string };
export type CommentMutation =
  | ({ kind: 'add'; comment: DesignComment } & CommentPinRevision)
  | { kind: 'restore'; comment: DesignComment; index?: number; restoreToken?: string; expectedBoardModified?: number }
  | { kind: 'setStatus'; id: string; status: DesignComment['status']; statusRestoreToken?: string }
  | { kind: 'delete'; id: string };

/** Comment selectors longer than this are never queried: a hostile or corrupt comments.json cannot stall the canvas. */
const MAX_COMMENT_SELECTOR = 256;
/** A docked-grid hover tag narrower than this (its board's remaining on-screen width) is dropped rather than clipped to nothing. */
const HOVER_TAG_MIN_PX = 36;
const BREAKPOINTS = [1440, 1280, 768, 390] as const;

export function placementPatch(before: BoardPlacement | undefined, after: BoardPlacement): BoardPlacementPatch {
  return Object.fromEntries(placementFields.filter(field => before?.[field] !== after[field]).map(field => [field, after[field] ?? null]));
}

export function applyPlacementPatch(before: BoardPlacement | undefined, patch: BoardPlacementPatch): BoardPlacement {
  const { x = patch.defaultX ?? 0, y = patch.defaultY ?? 0, width, group, theme, sessionId } = { ...before, ...patch };
  // Match the native delta save: moving or resizing opts out of automatic repacking.
  const auto = patch.auto ?? (!('x' in patch || 'y' in patch || 'width' in patch) && before?.auto);
  return { x, y, width: width ?? undefined, group: group ?? undefined, theme: theme ?? undefined, ...(sessionId ? { sessionId } : {}), ...(auto ? { auto } : {}) };
}

export function isEditableTextElement(el: HTMLElement): boolean {
  return !!safeNodeTextContent(el).trim() && !/^(BODY|HTML|SVG)$/.test(safeElementTagName(el)) && safeElementChildren(el).length === 0;
}

/** A CSS path from `body` that names one element: ids when unique, else nth-of-type. */
export function selectorPath(element: Element): string {
  const parts: string[] = [];
  for (let el: Element | null = element; el; el = safeParentElement(el)) {
    const rawTag = safeElementTagName(el);
    if (!rawTag || rawTag === 'HTML') break;
    const tag = rawTag.toLowerCase();
    if (tag === 'body') { parts.unshift('body'); break; }
    const id = safeElementGetAttribute(el, 'id') ?? '';
    const escapedId = id ? escapeCssIdent(id) : '';
    if (escapedId && safeQuerySelectorAll(safeOwnerDocument(el), `#${escapedId}`).length === 1) { parts.unshift(`#${escapedId}`); break; }
    const parent = safeParentElement(el);
    const same = parent ? [...safeElementChildren(parent)].filter(c => safeElementTagName(c) === rawTag) : [];
    const escapedTag = escapeCssIdent(tag);
    parts.unshift(same.length > 1 ? `${escapedTag}:nth-of-type(${same.indexOf(el) + 1})` : escapedTag);
  }
  return parts.join(' > ');
}

/** Implement in Code's mark: a crisp `</>` on the same 24px grid, stroke and resting colour as Theme and Duplicate
 *  (design-canvas.css sizes every strip icon to 14px at a 1.6 stroke), never the thread chips' `↗`. */
const CODE_ICON = '<svg class="icon design-implement-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m8 7-5 5 5 5M16 7l5 5-5 5M13.5 4.5l-3 15"/></svg>';
/** A strip button: out of the Tab order until the strip's roving tabindex makes it the one stop (design-canvas-input.ts
 *  `syncStripStop`). */
const action = (design: string, label: string, text: string, attrs: string, title = label) =>
  `<button type="button" data-design="${design}" aria-label="${label}" title="${title}" tabindex="-1" ${attrs}>${text}</button>`;

export function boardAriaLabel(name: string, canOpenFullView: boolean): string {
  return canOpenFullView ? `${name} artboard — press Enter to open in Full View` : `${name} artboard`;
}

/** A board's article: its header (quick actions, thread dot, name, score) and body (frame and hit area). The frame is
 *  detached until `syncFrameResidency` loads it; `onLoad` runs when its document has loaded. The article is one Tab
 *  stop (Enter or Space opens it: design-canvas-input.ts), so keyboard focus reveals its quick actions; its strip is one
 *  more Tab stop, and the arrow keys move within it (a roving tabindex). */
export function createBoard(name: string, world: HTMLElement, onLoad: (b: Board) => void, canOpenFullView = true): Board {
  const el = document.createElement('article'); el.className = 'design-board'; el.dataset.board = name;
  // A labelled group (it holds its quick-action buttons), announced as an artboard with how to open it.
  el.tabIndex = 0; el.setAttribute('role', 'group'); el.setAttribute('aria-roledescription', 'artboard');
  el.setAttribute('aria-label', boardAriaLabel(name, canOpenFullView));
  const n = escape(name), board = `data-board="${n}"`;
  const breakpoints = BREAKPOINTS.map(width => action('breakpoint', `Set artboard width to ${width}px`, String(width), `aria-pressed="false" data-width="${width}" ${board}`)).join('');
  const open = action('full-view-board', `Open ${n} in Full View`, icon('expand'), board, 'Open in Full View');
  el.innerHTML = `<header class="design-board-name" draggable="true" data-board-drag="${n}"><div class="design-board-actions" role="group" aria-label="${n} actions"><span class="design-board-breakpoints">${breakpoints}</span>${open}${action('board-theme', 'Toggle artboard theme', icon('moon'), board)}${action('duplicate', 'Duplicate artboard', icon('copy'), board)}${action('implement', 'Implement in Code', `${CODE_ICON}<span class="design-implement-label">Implement</span>`, board)}</div><div class="design-board-label"><span class="design-board-thread-dot" role="img" aria-label="Created in this thread" title="Created in this thread"></span><span class="design-board-title" title="${n}"><span class="design-board-title-text" aria-hidden="true">${escape(name.replace(/\.html$/i, ''))}</span><span class="sr-only">${n}</span></span><span class="design-board-score" role="img" aria-label="Audit score" hidden></span></div></header><div class="design-board-body"><iframe sandbox="allow-same-origin" referrerpolicy="no-referrer" tabindex="-1" title="${n}"></iframe><div class="design-board-placeholder" aria-hidden="true" hidden><strong>${n}</strong><small></small></div><div class="design-hit" ${board} title="${n}"></div></div>`;
  const frame = el.querySelector('iframe')!;
  const made: Board = { name, size: -1, modified: -1, html: '', x: 0, y: 0, width: WIDTH, height: HEIGHT, measured: false, el, frame };
  frame.addEventListener('load', () => onLoad(made));
  frame.remove(); world.append(el);
  return made;
}

/** Loads `b`'s source into its frame with the design system and `theme`: only a resident frame, unless `detached` (a
 *  frame about to be inserted, whose document goes in first so it loads once). */
export function writeFrame(b: Board, tokensCss: string, theme: 'light' | 'dark', detached = false): void {
  if (!detached && !b.frame.isConnected) return;
  const budget = previewImageBudget();
  b.frame.dataset.previewTheme = theme;
  b.frame.srcdoc = applyPreviewColorScheme(injectDesignSystem(b.html, tokensCss, theme, { viewportHeight: b.declaredHeight ?? firstScreenHeight(b.width) }, budget), theme);
  b.tokenBudget = budget;
}

/** Restyles a loaded frame in place (true), so it keeps its scroll and never reloads; false when it has no tokens yet. */
export function restyleFrame(b: Board, tokensCss: string, theme: 'light' | 'dark'): boolean {
  const viewportHeight = b.declaredHeight ?? firstScreenHeight(b.width);
  return !!b.tokenBudget && syncBoardFrameTheme(
    b.frame,
    theme,
    artboardViewportStyle(viewportHeight) + offlineCss(designSystemStyle(tokensCss), { viewportHeight }, false, { ...b.tokenBudget }),
  );
}

/** Measure the resident, token-styled document at its declared height or its first-screen viewport. For undeclared
 *  heights, a second probe removes the viewport floor from scrollHeight without shrinking viewport-sized boards. */
export function measureFrame(b: Board, maxHeight: number): { doc: Document; height: number } | null {
  const doc = b.frame.contentDocument, body = doc ? safeDocumentBody(doc) : null, docEl = doc ? safeDocumentElement(doc) : null;
  if (!b.frame.isConnected || !doc || !safeQuerySelector(doc, '[data-pandacode-tokens]') || !body || !docEl) return null;
  const refHeight = b.declaredHeight ?? firstScreenHeight(b.width);
  safeElementStyle(docEl)?.setProperty('--pandacode-vh', `${refHeight / 100}px`, 'important');
  b.frame.style.height = `${refHeight}px`;
  const scrollExtent = (viewport: number) => Math.max(viewport, safeElementMetric(docEl, 'scrollHeight'), safeElementMetric(body, 'scrollHeight'));
  const tallHeight = scrollExtent(refHeight);
  if (b.declaredHeight !== undefined) return { doc, height: Math.min(maxHeight, tallHeight) };
  const bottomOf = (element: Element) => Element.prototype.getBoundingClientRect.call(element).bottom;
  let bottom = Math.max(bottomOf(body), bottomOf(docEl));
  // A positioned child may paint a full viewport without contributing to the body or root's layout height.
  const children = safeElementChildren(body);
  for (let i = 0; i < Math.min(children.length, 16) && bottom < refHeight * .85; i++) {
    bottom = Math.max(bottom, bottomOf(children[i]));
  }
  b.frame.style.height = '1px';
  const shortHeight = scrollExtent(1);
  const tallContent = tallHeight > refHeight ? tallHeight : bottom;
  const viewportSized = tallContent >= refHeight * .85 && shortHeight < Math.min(tallContent, refHeight) * .85;
  const height = viewportSized ? tallHeight : shortHeight;
  return { doc, height: Math.min(maxHeight, height === 1 ? 40 : height) };
}

/** A board's header score once its audit lands. */
export function showScore(b: Board, score: number): void {
  const el = b.el.querySelector<HTMLElement>('.design-board-score')!;
  el.hidden = false; el.innerHTML = scoreHtml(score); el.title = scoreLabel(score); el.setAttribute('aria-label', el.title);
}

export function selectionOf(b: Board, element: HTMLElement): Selection {
  const box = Element.prototype.getBoundingClientRect.call(element);
  return { artboard: b.name, selector: selectorPath(element), bbox: { x: box.x, y: box.y, width: box.width, height: box.height }, element };
}

/** The board element under a viewport point. A malformed board document fails quietly (no hover, no selection). */
export function hitAt(boards: readonly Board[], clientX: number, clientY: number, zoom: number): Selection | null {
  try {
    const hit = document.elementsFromPoint(clientX, clientY).find(el => el.classList.contains('design-hit')) as HTMLElement | undefined;
    const b = boards.find(b => b.name === hit?.dataset.board), doc = b?.frame.contentDocument; if (!b || !doc || !hit) return null;
    const rect = hit.getBoundingClientRect(), point = Document.prototype.elementFromPoint.call(doc, (clientX - rect.left) / zoom, (clientY - rect.top) / zoom) as HTMLElement | null;
    // Blank board area below the content hits the root `html` element, which has no selector: it pins to the page (`body`).
    const element = point && safeElementTagName(point) === 'HTML' ? safeDocumentBody(doc) as HTMLElement | null : point;
    return element ? selectionOf(b, element) : null;
  } catch { return null; }
}

/** Follow live elements; area pins and unresolved selectors keep their saved boxes. */
export function commentBox(c: DesignComment, b: Board): Bbox {
  if (c.selector === 'body' || c.selector === 'html') return c.bbox;
  try {
    const element = c.selector.length > MAX_COMMENT_SELECTOR ? null : safeQuerySelector(b.frame.contentDocument, c.selector);
    if (element) { const r = Element.prototype.getBoundingClientRect.call(element); return { x: r.x, y: r.y, width: r.width, height: r.height }; }
  } catch { /* A prior selector can become invalid after an agent edit. */ }
  return c.bbox;
}
/** The row and pin warning when a comment's element can no longer be found on its board (the pin keeps its stored box),
 *  as the phone words it (`MOVED_SINCE_COMMENT` in mobile/src/ui/design/geometry.ts). */
export const MOVED_SINCE_COMMENT = 'Moved since comment';
/** True when `c` pins an element that is gone from `b`'s current document (its selector no longer matches after an
 *  edit), so its pin keeps the stored box and is marked as moved since the comment. A page pin (`body`/`html`) always
 *  resolves, and a board whose document is not loaded (a released frame, or one still navigating, before its tokens are
 *  injected) never counts as moved; design-canvas.ts `movedSince` keeps the last verdict for the board's revision. */
export function commentMoved(c: DesignComment, b: Board | undefined): boolean {
  const doc = b?.frame.contentDocument;
  if (!doc || !safeQuerySelector(doc, '[data-pandacode-tokens]') || c.selector === 'body' || c.selector === 'html') return false;
  try { return c.selector.length > MAX_COMMENT_SELECTOR || !safeQuerySelector(doc, c.selector); } catch { return true; }
}

/** A mark over a board. Every mark carries its board's name, so Full View framing one board hides the others'. */
export function boxHtml(cls: string, name: string, at: Point, box: Bbox, active: boolean, attrs = '', style = '', inner = ''): string {
  return `<div class="${cls}" data-board="${escape(name)}"${active ? ' data-full-active' : ''} ${attrs} style="left:${at.x + box.x}px;top:${at.y + box.y}px;width:${box.width}px;height:${box.height}px;${style}">${inner}</div>`;
}

/** A comment's box on a docked thumbnail, cut to the part of the board it shows (null when none of it does), so its
 *  frame never reaches into the canvas margin. */
function dockedMarkBox(b: Board, box: Bbox, shown: number): Bbox | null {
  const x = Math.min(b.width, Math.max(0, box.x)), y = Math.min(shown, Math.max(0, box.y));
  const width = Math.min(b.width, Math.max(0, box.x + box.width)) - x, height = Math.min(shown, Math.max(0, box.y + box.height)) - y;
  return width > 0 && height > 0 ? { x, y, width, height } : null;
}

const pinCollisionWorlds = new WeakSet<HTMLElement>();
/** Measure after camera/clamping changes: element boxes can differ while their pins share the same 24px hit area. */
function observePinCollisions(world: HTMLElement): void {
  if (pinCollisionWorlds.has(world)) return;
  pinCollisionWorlds.add(world);
  const observer = new MutationObserver(records => {
    if (!records.some(r => r.target === world || (r.target instanceof HTMLElement && r.target.classList.contains('design-mark') && r.attributeName !== 'style'))) return;
    const zoom = 1 / (parseFloat(getComputedStyle(world).getPropertyValue('--inverse')) || 1);
    // Read the unfanned screen rectangles together, then write offsets, without measuring between writes.
    const pins = [...world.querySelectorAll<HTMLElement>(':scope > .design-mark > .design-pin')].map(pin => {
      const mark = pin.parentElement!, rect = pin.getBoundingClientRect();
      const previous = (parseFloat(getComputedStyle(pin).marginLeft) || 0) * zoom;
      const width = Math.max(24, rect.width), height = Math.max(24, rect.height);
      return { mark, visible: rect.width > 0 && rect.height > 0, x: rect.x - previous + (rect.width - width) / 2, y: rect.y + (rect.height - height) / 2, width, height };
    });
    const placed: { x: number; y: number; width: number; height: number }[] = [];
    for (const pin of pins) {
      if (!pin.visible) continue;
      let fan = 0;
      // Walk left to right so moving past a hit area never needs to revisit an earlier one.
      for (const p of placed) {
        if (pin.x + fan * 26 < p.x + p.width && pin.x + fan * 26 + pin.width > p.x && pin.y < p.y + p.height && pin.y + pin.height > p.y) {
          fan = Math.max(fan + 1, Math.ceil((p.x + p.width + 2 - pin.x) / 26));
        }
      }
      placed.push({ x: pin.x + fan * 26, y: pin.y, width: pin.width, height: pin.height });
      placed.sort((a, b) => a.x - b.x);
      if (fan) {
        if (pin.mark.dataset.pinFan !== String(fan)) {
          pin.mark.dataset.pinFan = String(fan);
          pin.mark.style.setProperty('--pin-fan', String(fan));
        }
      } else if (pin.mark.hasAttribute('data-pin-fan')) {
        delete pin.mark.dataset.pinFan;
        pin.mark.style.removeProperty('--pin-fan');
      }
    }
  });
  // The camera updates the world's style; syncMarkPins updates inside/dot mode after every zoom. Child changes cover
  // new comments. Ignore our own fan writes, keeping this a single pre-paint pass with no animation or input gate.
  observer.observe(world, { childList: true, subtree: true, attributes: true, attributeFilter: ['style', 'data-pin-inside', 'data-pin-dot'] });
}
/** The open comments' numbered pins over their boards. A pin below a docked thumbnail's first screen would float under
 *  its board: it shows again in Full View. Always emits the board-edge `--pin-*` variables and local coordinates so
 *  docked grids and zoomed-out / edge-adjacent pins stay compact and clamped inside their board. `moved` names the
 *  comments whose element is gone from the board (`commentMoved`): their pins keep the stored box, dashed and dimmed
 *  (`data-pin-moved`, design-canvas.css), and say so in their accessible name. */
export function commentMarksHtml(comments: DesignComment[], boards: Board[], o: { docked: boolean; posOf(b: Board): Point; shownHeight(b: Board): number; active(name: string): boolean; moved?(c: DesignComment, b: Board): boolean }): string {
  const world = boards[0]?.el.parentElement;
  if (world) observePinCollisions(world);
  // Numbers are stable (`commentNumber`): a pin keeps its comment's place in comments.json, resolved comments included.
  return comments.map((c, i) => ({ c, number: i + 1 })).filter(({ c }) => c.status === 'open').map(({ c, number }) => {
    const b = boards.find(b => b.name === c.artboard), found = b && commentBox(c, b);
    if (!b || !found || found.y >= o.shownHeight(b)) return '';
    const shown = o.shownHeight(b), box = o.docked ? dockedMarkBox(b, found, shown) : found;
    if (!box) return '';
    const moved = !!o.moved?.(c, b);
    const edges = `--pin-x0:${-box.x}px;--pin-x1:${b.width - box.x}px;--pin-y0:${-box.y}px;--pin-y1:${shown - box.y}px`;
    // The mark draws the pin (its ::after); the pin button over it (`.design-pin`, sized by the same rules) is what a
    // pointer or Tab reaches. Its name carries the number, which a docked dot (`data-pin-dot`) does not draw, and its
    // preview shows the comment's text on hover or focus. A pin whose element is gone adds the warning to its name.
    const quote = stripHiddenText(c.text).replace(/\s+/g, ' ').trim(), short = quote.length > 80 ? `${quote.slice(0, 79)}…` : quote;
    const name = escape(`Comment ${number}${short ? `: ${short}` : ''}${moved ? `, ${MOVED_SINCE_COMMENT}` : ''}`);
    // The preview is the button's ::after (`data-preview`), so the text is not repeated in the page's text content.
    const pin = `<button type="button" class="design-pin" data-design="open-comment" data-pin-for="${escape(c.id)}" tabindex="-1" aria-label="${name}"${short ? ` data-preview="${escape(short)}"` : ''}><span class="design-pin-number" aria-hidden="true">${number}</span></button>`;
    return boxHtml('design-mark', b.name, o.posOf(b), box, o.active(b.name), `data-comment="${escape(c.id)}" data-number="${number}" data-pin-x="${box.x}" data-pin-y="${box.y}"${moved ? ' data-pin-moved' : ''}`, edges, pin);
  }).join('');
}
/** A highlight clipped to the part of the board that shows (`shownHeight`); empty when none of it does. */
export function highlightHtml(cls: string, b: Board, at: Point, shownHeight: number, box: Bbox, active: boolean): string {
  const clampX = (x: number) => Math.min(b.width, Math.max(0, x));
  const clampY = (y: number) => Math.min(shownHeight, Math.max(0, y));
  const x = clampX(box.x), y = clampY(box.y);
  const width = clampX(box.x + box.width) - x, height = clampY(box.y + box.height) - y;
  if (width <= 0 || height <= 0) return '';
  return boxHtml(cls, b.name, at, { x, y, width, height }, active, '', 'outline-offset:calc(-2px * var(--inverse))');
}

/** The element tag over a hovered element. In the docked grid (`wrapped`) it never reaches past its own board and is
 *  dropped on a sliver. */
export function hoverLabel(b: Board, at: Point, next: Selection, zoom: number, wrapped: boolean, active: boolean): HTMLElement {
  const label = document.createElement('span'); label.className = 'design-hover-label'; label.dataset.board = b.name; label.toggleAttribute('data-full-active', active);
  const tag = stripHiddenText(safeElementTagName(next.element).toLowerCase());
  const firstClass = stripHiddenText((safeElementGetAttribute(next.element, 'class') ?? '').trim().split(/\s+/)[0])
    .slice(0, 48);
  label.textContent = `${tag}${firstClass ? '.' + firstClass : ''} · ${Math.round(next.bbox.width)}×${Math.round(next.bbox.height)}`;
  label.classList.toggle('inside-top', next.bbox.y * zoom < 24);
  if (wrapped) { const room = (b.width - Math.min(b.width, Math.max(0, next.bbox.x))) * zoom; label.style.maxWidth = `${room.toFixed(1)}px`; label.hidden = room < HOVER_TAG_MIN_PX; }
  label.style.left = `${at.x + next.bbox.x}px`; label.style.top = `${at.y + next.bbox.y}px`;
  return label;
}

/** Red lines from box `a` to the board's edges, or (with `target`) to another element's box. */
export function drawMeasurements(world: HTMLElement, b: Board, at: Point, zoom: number, active: boolean, a: Bbox, target: Bbox | null): void {
  const line = (x: number, y: number, distance: number, vertical: boolean) => {
    if (Math.round(Math.abs(distance)) === 0) return; // a 0 px redline says nothing
    const el = document.createElement('div'); el.className = `design-redline ${vertical ? 'vertical' : 'horizontal'}`; el.dataset.board = b.name; el.toggleAttribute('data-full-active', active);
    const length = `${Math.max(1 / zoom, Math.abs(distance))}px`;
    Object.assign(el.style, { left: `${at.x + x}px`, top: `${at.y + y}px`, width: vertical ? '0px' : length, height: vertical ? length : '0px' });
    const label = document.createElement('span'); label.textContent = `${Math.round(Math.abs(distance))} px`; el.append(label); world.append(el);
  };
  if (!target) {
    line(0, a.y + a.height / 2, a.x, false); line(a.x + a.width, a.y + a.height / 2, b.width - a.x - a.width, false);
    line(a.x + a.width / 2, 0, a.y, true); line(a.x + a.width / 2, a.y + a.height, b.height - a.y - a.height, true);
    return;
  }
  const span = (aStart: number, aSize: number, tStart: number, tSize: number) => tStart >= aStart + aSize ? [aStart + aSize, tStart]
    : aStart >= tStart + tSize ? [tStart + tSize, aStart] : [Math.min(aStart, tStart), Math.max(aStart, tStart)];
  const horizontal = span(a.x, a.width, target.x, target.width), vertical = span(a.y, a.height, target.y, target.height);
  line(horizontal[0], a.y + a.height / 2, horizontal[1] - horizontal[0], false); line(a.x + a.width / 2, vertical[0], vertical[1] - vertical[0], true);
}

/** Alpha channel of a computed CSS colour (`0` for transparent, `1` for opaque `rgb(...)`). */
export function colorAlpha(color: string): number {
  if (!color || color === 'transparent') return 0;
  const alpha = color.match(/(?:^rgba\([^)]*,|\/)\s*([\d.]+)(%)?\s*\)$/);
  if (!alpha) return 1;
  return alpha[2] ? Number(alpha[1]) / 100 : Number(alpha[1]);
}

/** The nearest opaque background behind `element` (its own or an ancestor's), so the editor reads like the text it edits. */
function opaqueBackground(element: HTMLElement): string {
  const view = safeDefaultView(safeOwnerDocument(element));
  if (!view) return 'var(--design-artboard-canvas)';
  for (let el: HTMLElement | null = element; el; el = safeParentElement(el)) {
    const candidate = view.getComputedStyle(el).backgroundColor;
    if (colorAlpha(candidate) >= 1) return candidate;
  }
  return 'var(--design-artboard-canvas)';
}

/** True when `element` or any ancestor up to the nearest opaque (`alpha >= 1`) fill paints a background-image
 *  (e.g. a gradient CTA) or a translucent fill (`0 < alpha < 1`, e.g. a glass card over a light/dark page). */
function needsTransparentEditorBackground(element: HTMLElement): boolean {
  const view = safeDefaultView(safeOwnerDocument(element));
  if (!view) return false;
  for (let el: HTMLElement | null = element; el; el = safeParentElement(el)) {
    const s = view.getComputedStyle(el);
    if (s.backgroundImage && s.backgroundImage !== 'none') return true;
    const alpha = colorAlpha(s.backgroundColor);
    if (alpha >= 1) return false;
    if (alpha > 0) return true;
  }
  return false;
}

function editorPreviewTheme(doc: Document | null, view: Window | null, previewTheme?: BoardTheme): BoardTheme {
  if (previewTheme === 'light' || previewTheme === 'dark') return previewTheme;
  try {
    const frame = view?.frameElement;
    if (frame instanceof HTMLIFrameElement && (frame.dataset.previewTheme === 'light' || frame.dataset.previewTheme === 'dark')) {
      return frame.dataset.previewTheme;
    }
  } catch { /* Detached or inaccessible frame falls back to the document's theme attribute. */ }
  const root = doc && safeDocumentElement(doc);
  return root && safeElementGetAttribute(root, 'data-theme') === 'dark' ? 'dark' : 'light';
}

/** The in-place text editor laid over `next` (a leaf text element), in its own type, geometry and colours. */
export function createTextEditor(next: Selection, at: Point, previewTheme?: BoardTheme): HTMLElement {
  const edit = document.createElement('div'); edit.className = 'design-text-editor'; edit.contentEditable = 'plaintext-only';
  edit.setAttribute('role', 'textbox'); edit.setAttribute('aria-label', 'Edit element text'); edit.textContent = safeNodeTextContent(next.element);
  const doc = safeOwnerDocument(next.element), view = safeDefaultView(doc)!;
  edit.dataset.previewTheme = editorPreviewTheme(doc, view, previewTheme);
  const style = view.getComputedStyle(next.element);
  const bg = needsTransparentEditorBackground(next.element) ? 'transparent' : opaqueBackground(next.element);
  Object.assign(edit.style, {
    left: `${at.x + next.bbox.x}px`, top: `${at.y + next.bbox.y}px`, width: `${next.bbox.width}px`, minHeight: `${next.bbox.height}px`,
    boxSizing: 'border-box', fontStyle: style.fontStyle, textAlign: style.textAlign, textTransform: style.textTransform,
    paddingTop: style.paddingTop, paddingRight: style.paddingRight, paddingBottom: style.paddingBottom, paddingLeft: style.paddingLeft,
    borderTopWidth: style.borderTopWidth, borderRightWidth: style.borderRightWidth, borderBottomWidth: style.borderBottomWidth, borderLeftWidth: style.borderLeftWidth,
    borderTopStyle: style.borderTopStyle, borderRightStyle: style.borderRightStyle, borderBottomStyle: style.borderBottomStyle, borderLeftStyle: style.borderLeftStyle,
    borderTopColor: style.borderTopColor, borderRightColor: style.borderRightColor, borderBottomColor: style.borderBottomColor, borderLeftColor: style.borderLeftColor,
    color: style.color, backgroundColor: bg,
  });
  // Mirror the selected artboard element's computed typography and radius onto the overlay editor.
  for (const [prop, value] of [
    ['font-family', style.fontFamily], ['font-size', style.fontSize], ['font-weight', style.fontWeight],
    ['line-height', style.lineHeight], ['letter-spacing', style.letterSpacing], ['border-radius', style.borderRadius],
  ] as const) edit.style.setProperty(prop, value);
  if (style.display === 'flex' || style.display === 'inline-flex') {
    Object.assign(edit.style, {
      display: 'flex', alignItems: style.alignItems, justifyContent: style.justifyContent, flexDirection: style.flexDirection,
    });
  }
  return edit;
}

/* ---------- direct edits: in-place text, Quick style and the kept text draft ---------- */

export type EditDeps<Context> = {
  world: HTMLElement;
  viewport: HTMLElement;
  /** The recovery notice under the toolbar and its buttons. */
  recovery: HTMLElement;
  tool(name: string): HTMLButtonElement;
  call<T>(command: string, args?: Record<string, unknown>): Promise<T>;
  fail(message: string, error: unknown): void;
  boards(): readonly Board[];
  posOf(b: Board): Point;
  visible(): boolean;
  editContext(): (Context & { checkoutId?: string }) | null;
  readArgs(context: Context): Record<string, unknown>;
  ipcArgs(context: Context): Record<string, unknown>;
  viewGen(): number;
  currentView(gen: number): boolean;
  rewrite(b: Board, html: string, revision: { modified: number; size: number }, expectedModified: number): void;
  /** One undo step: the board's source before and after. */
  record(entry: { name: string; beforeHtml: string; afterHtml: string }): void;
  refresh(): Promise<void>;
};
export type DirectEdits = ReturnType<typeof createDirectEdits>;

/** A refresh can read our save before the reply, or it can already have read a newer revision.
 *  Native revisions are non-monotonic 53-bit FNV-1a hashes, so match exact expected or written revisions. */
export function canApplyHtmlSave(board: Board | undefined, expectedModified: number, modified?: number): board is Board {
  return !!board && (board.modified === expectedModified || (modified !== undefined && board.modified === modified));
}

/** Edits write the authored source (edited in an inert template, `editArtboardSource`), conditionally on the revision
 *  they started from. A text edit that cannot be saved is kept as a draft the user can copy, apply to the latest
 *  revision or dismiss, never lost. */
export function createDirectEdits<Context>(deps: EditDeps<Context>) {
  const { recovery, tool } = deps;
  let editor: HTMLElement | null = null, cancelEdit: (() => void) | null = null;
  let kept: (TextDraft & { reason: string }) | null = null, applying = false;
  const part = (cls: string) => recovery.querySelector<HTMLElement>(cls)!;

  async function writeElement(b: Board, selector: string, change: (element: HTMLElement) => void, source: { html: string; modified: number } = b, textDraft?: TextDraft): Promise<boolean> {
    const context = deps.editContext(), gen = deps.viewGen();
    if (!context) return false;
    const boards = deps.boards(), live = boards.includes(b) ? b : boards.find(board => board.name === b.name);
    if (!live) {
      if (textDraft) {
        kept = { ...textDraft, reason: `${b.name} is temporarily unavailable.` };
        renderRecovery();
        deps.fail('Could not save artboard; refreshing the latest version', new Error(kept.reason));
      }
      return false;
    }
    const { html: beforeHtml, modified: expectedModified } = source;
    try {
      const html = editArtboardSource(beforeHtml, selector, change);
      if (html === undefined) {
        if (!textDraft) return false;
        throw new Error('The text layer is no longer available.');
      }
      const result = await deps.call<{ modified: number; size: number }>('design_write', { ...deps.ipcArgs(context), name: live.name, html, expectedModified });
      if (!deps.currentView(gen)) return false;
      const current = deps.boards().find(board => board.name === live.name);
      if (!canApplyHtmlSave(current, expectedModified, result.modified)) return false;
      deps.record({ name: live.name, beforeHtml, afterHtml: html });
      deps.rewrite(current, html, result, expectedModified);
      return true;
    } catch (error) {
      if (deps.currentView(gen)) {
        if (textDraft) { kept = { ...textDraft, reason: errorText(error) }; renderRecovery(); }
        deps.fail('Could not save artboard; refreshing the latest version', error); await deps.refresh();
      }
      return false;
    }
  }
  function renderRecovery(): void {
    recovery.hidden = !kept;
    part('.design-text-recovery-reason').textContent = kept?.reason ?? '';
    part('.design-text-recovery-draft').textContent = kept?.text ?? '';
    tool('apply-text-draft').setAttribute('aria-disabled', String(applying));
    tool('dismiss-text-draft').setAttribute('aria-disabled', String(applying));
  }
  function dismissRecovery(): void {
    if (applying) return;
    const focused = recovery.contains(document.activeElement);
    kept = null; renderRecovery();
    if (focused) deps.viewport.focus({ preventScroll: true });
  }
  async function applyDraft(): Promise<void> {
    const draft = kept, context = deps.editContext(), gen = deps.viewGen();
    if (!draft || !context || applying) return;
    applying = true;
    renderRecovery();
    try {
      const args = deps.readArgs(context);
      const source = await deps.call<ArtboardSnapshot | string>('design_read', { ...args, name: draft.artboard, exact: true }).catch(error => {
        const message = errorText(error);
        if (isNoArtboard(message) || /^There are no artboards yet\./i.test(message)) throw new Error('The artboard is no longer available.');
        throw error;
      });
      if (!deps.currentView(gen) || kept !== draft) return;
      if (typeof source !== 'string' && context.checkoutId && source.checkoutId && source.checkoutId !== context.checkoutId) { await deps.refresh(); return; }
      // A legacy host can ignore `exact` or omit the filename. Verify what it returned before writing.
      const name = typeof source === 'string' ? undefined : source.name;
      const exact = name === undefined
        ? (await deps.call<Artboard[]>('design_list', args)).some(board => board.name === draft.artboard)
        : name === draft.artboard;
      if (!deps.currentView(gen) || kept !== draft) return;
      const b = deps.boards().find(board => board.name === draft.artboard);
      if (!exact || !b) throw new Error('The artboard is no longer available.');
      const snapshot = typeof source === 'string' ? { html: source, modified: b.modified } : source;
      const saved = await writeElement(b, draft.selector, element => {
        if (safeElementChildren(element).length) throw new Error('The layer now contains other elements.');
        setSafeNodeTextContent(element, draft.text);
      }, snapshot, draft);
      if (saved && kept === draft) { applying = false; dismissRecovery(); }
    } catch (error) {
      if (deps.currentView(gen) && kept === draft) kept = { ...draft, reason: errorText(error) };
    } finally {
      if (deps.currentView(gen)) { applying = false; renderRecovery(); }
    }
  }
  /** In-place text editing on a leaf text element: Enter or blur saves, Escape cancels; IME composition keeps its keys. */
  function editText(next: Selection): void {
    if (!deps.editContext() || !next.element.isConnected || !safeDefaultView(safeOwnerDocument(next.element)) || !isEditableTextElement(next.element)) return;
    const b = deps.boards().find(b => b.name === next.artboard);
    if (!b) return;
    cancelEdit?.();
    const gen = deps.viewGen(), source = { html: b.html, modified: b.modified };
    const hideSourceText = needsTransparentEditorBackground(next.element);
    const sourceStyle = hideSourceText ? safeElementStyle(next.element) : null;
    const prevColor = sourceStyle ? sourceStyle.getPropertyValue('color') : '';
    const prevColorPriority = sourceStyle ? sourceStyle.getPropertyPriority('color') : '';
    const prevShadow = sourceStyle ? sourceStyle.getPropertyValue('text-shadow') : '';
    const prevShadowPriority = sourceStyle ? sourceStyle.getPropertyPriority('text-shadow') : '';
    const frameTheme = b.frame.dataset.previewTheme;
    const edit = createTextEditor(next, deps.posOf(b), frameTheme === 'dark' || frameTheme === 'light' ? frameTheme : undefined); editor = edit;
    if (sourceStyle) {
      sourceStyle.setProperty('color', 'transparent', 'important');
      sourceStyle.setProperty('text-shadow', 'none', 'important');
    }
    let finished = false;
    const finish = (keep: boolean) => {
      if (finished) return;
      finished = true;
      if (sourceStyle && next.element.isConnected) {
        if (prevColor) sourceStyle.setProperty('color', prevColor, prevColorPriority);
        else sourceStyle.removeProperty('color');
        if (prevShadow) sourceStyle.setProperty('text-shadow', prevShadow, prevShadowPriority);
        else sourceStyle.removeProperty('text-shadow');
      }
      const text = edit.textContent ?? '';
      edit.remove(); editor = null; cancelEdit = null;
      if (keep && deps.currentView(gen) && deps.visible()) void writeElement(b, next.selector, element => { setSafeNodeTextContent(element, text); }, source, { artboard: b.name, selector: next.selector, text });
      deps.viewport.focus();
    };
    cancelEdit = () => finish(false);
    edit.addEventListener('keydown', event => { if (isImeKey(event)) return; if (event.key === 'Escape' || (event.key === 'Enter' && !event.shiftKey)) { event.preventDefault(); event.stopPropagation(); finish(event.key !== 'Escape'); } });
    edit.addEventListener('blur', () => finish(true)); edit.addEventListener('pointerdown', event => event.stopPropagation());
    deps.world.append(edit); edit.focus();
    const range = document.createRange(); range.selectNodeContents(edit); const sel = window.getSelection(); sel?.removeAllRanges(); sel?.addRange(range);
  }
  return {
    writeElement, editText, applyDraft, dismissRecovery, renderRecovery,
    /** The kept draft's text, for Copy draft. */
    draftText: (): string | null => kept?.text ?? null,
    /** True while the in-place editor is open (Escape cancels it before anything else). */
    editing: (): boolean => editor !== null,
    /** Closes the in-place editor without saving. */
    cancel: (): void => { cancelEdit?.(); },
    /** A new checkout: no draft kept. */
    reset(): void { kept = null; applying = false; renderRecovery(); },
  };
}
