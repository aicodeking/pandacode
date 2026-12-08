// What the comment composer calls a new pin's spot, the preview's reserved shape before its image
// loads, reply authors and Android's zoom steps. No React Native here, so tests/design.test.ts runs it in node.
import type { Bbox, CommentReply, DesignComment, PreviewElement } from '../../connect/api/design.ts';
import { stripHidden } from '../../store/generative.ts';
import type { Point } from './geometry.ts';

/** Friendly roles for tags, as desktop's composer names them (design-canvas-panels.ts `ELEMENT_ROLES`). */
const ELEMENT_ROLES: Record<string, string> = {
  a: 'link', button: 'button', h1: 'heading', h2: 'heading', h3: 'heading', h4: 'heading', h5: 'heading', h6: 'heading',
  p: 'paragraph', img: 'image', picture: 'image', svg: 'icon', input: 'field', textarea: 'text field', select: 'menu',
  label: 'label', li: 'list item', ul: 'list', ol: 'list', nav: 'navigation', header: 'header', footer: 'footer',
  main: 'main area', section: 'section', article: 'article', aside: 'sidebar', form: 'form', table: 'table',
  figure: 'figure', video: 'video', span: 'text', strong: 'text', em: 'text', small: 'text', div: 'container',
  blockquote: 'quote', hr: 'divider',
};
/** The longest element label the composer quotes before cutting it short. */
const MAX_TARGET_LABEL = 40;
// Hidden characters (bidi controls, zero-width marks, tags, variation selectors, controls) go by the same rule as
// board captions, the desktop's stripHiddenText.
const clean = (text: string) => stripHidden(text).replace(/\s+/g, ' ').trim();
export const elementRole = (tag: string): string => ELEMENT_ROLES[clean(tag).toLowerCase()] ?? clean(tag).toLowerCase();

/** An element as desktop's composer names it: `\u201cStart free\u201d (link)`, `container .intro`, or just the role. */
export function friendlyTarget(tag: string, label: string): string {
  const role = elementRole(tag);
  const full = clean(label);
  if (!full || full.toLowerCase() === clean(tag).toLowerCase()) return role;
  const text = full.length > MAX_TARGET_LABEL ? `${full.slice(0, MAX_TARGET_LABEL - 1).trimEnd()}…` : full;
  return /^[#.]/.test(text) ? `${role} ${text}` : `\u201c${text}\u201d (${role})`;
}

/** Render accessible targets in batches without dropping later hit-map entries. */
export const ELEMENT_PIN_PAGE_SIZE = 100;
export interface ElementPinTarget { label: string; element: PreviewElement; at: Point }

/** Named targets in document order; duplicate entries disappear, repeated names get a spoken ordinal. */
export function elementPinTargets(elements?: readonly PreviewElement[]): ElementPinTarget[] {
  const seen = new Set<string>();
  const names = new Map<string, number>();
  const targets: ElementPinTarget[] = [];
  for (const element of elements ?? []) {
    const { x, y, width, height } = element.bbox;
    if (![x, y, width, height].every(Number.isFinite) || width <= 0 || height <= 0) continue;
    const key = JSON.stringify([element.tag, clean(element.label), element.id, element.classes, x, y, width, height]);
    if (seen.has(key)) continue;
    seen.add(key);
    const name = friendlyTarget(element.tag, element.label || (element.id ? `#${element.id}` : element.classes?.length ? `.${element.classes[0]}` : element.tag));
    const count = (names.get(name) ?? 0) + 1;
    names.set(name, count);
    targets.push({ label: count > 1 ? `${name}, ${count}` : name, element, at: { x: x + width / 2, y: y + height / 2 } });
  }
  return targets;
}

/** Search the full labels, tags and ids before paging; ordinals stay stable across searches. */
export function elementPinPage(targets: readonly ElementPinTarget[], query = '', limit = ELEMENT_PIN_PAGE_SIZE) {
  const search = clean(query).toLowerCase();
  const matches = search ? targets.filter(({ element }) =>
    [element.label, element.tag, element.id ?? ''].some(value => clean(value).toLowerCase().includes(search))) : targets;
  const visible = matches.slice(0, limit);
  return {
    targets: visible, total: matches.length, hasMore: visible.length < matches.length,
    summary: `${matches.length} ${matches.length === 1 ? 'element' : 'elements'}. Showing ${visible.length}.`,
  };
}

/** The smallest element whose box holds `at` (artboard CSS pixels), or null. */
export function elementAt(elements: readonly PreviewElement[] | undefined, at: Point): PreviewElement | null {
  let best: PreviewElement | null = null;
  for (const e of elements ?? []) {
    const { x, y, width, height } = e.bbox;
    if (at.x < x || at.y < y || at.x > x + width || at.y > y + height) continue;
    if (!best || width * height < best.bbox.width * best.bbox.height) best = e;
  }
  return best;
}

/** Where on the page `at` falls, in thirds: "Page · upper left", "Page · center", "Page · lower right". */
export function areaLabel(at: Point, page: { width: number; height: number }): string {
  const third = (n: number, length: number) => (length > 0 && Number.isFinite(n) ? Math.min(2, Math.max(0, Math.floor((n / length) * 3))) : 1);
  const row = ['upper', 'middle', 'lower'][third(at.y, page.height)];
  const column = ['left', 'center', 'right'][third(at.x, page.width)];
  const area = row === 'middle' ? (column === 'center' ? 'center' : `middle ${column}`) : column === 'center' ? `${row} center` : `${row} ${column}`;
  return `Page · ${area}`;
}

/** The composer's location line: the element under the pin when the host sent a hit map, else the page area. */
export function draftTarget(at: Point, page: { width: number; height: number }, elements?: readonly PreviewElement[]): string {
  const hit = elementAt(elements, at);
  return hit ? `Comment on ${friendlyTarget(hit.tag, hit.label)}` : areaLabel(at, page);
}

/** The overlap of two boxes over their union (0 to 1). */
function overlap(a: Bbox, b: Bbox): number {
  const w = Math.min(a.x + a.width, b.x + b.width) - Math.max(a.x, b.x);
  const h = Math.min(a.y + a.height, b.y + b.height) - Math.max(a.y, b.y);
  if (!(w > 0) || !(h > 0)) return 0;
  const shared = w * h;
  return shared / (a.width * a.height + b.width * b.height - shared);
}
/** How much a hit-map box must overlap a comment's box to stand for its element. */
const MIN_OVERLAP = 0.5;

/** The hit-map element whose box best matches `bbox`; for a point-sized box, the smallest element under it. */
export function elementFor(elements: readonly PreviewElement[] | undefined, bbox: Bbox): PreviewElement | null {
  if (!(bbox.width > 0) || !(bbox.height > 0)) return elementAt(elements, { x: bbox.x, y: bbox.y });
  let best: PreviewElement | null = null, bestScore = MIN_OVERLAP;
  for (const e of elements ?? []) {
    const score = overlap(bbox, e.bbox);
    if (score >= bestScore && (score > bestScore || !best)) { best = e; bestScore = score; }
  }
  return best;
}

/** Where a comment's pin belongs on the current preview: the live element's box, or the stored one when it can't be resolved. */
export interface LiveAnchor {
  bbox: Bbox;
  /** Confirmed by a matched element whose box changed. */
  moved: boolean;
  /** The hit map cannot prove the selector's identity. */
  unverified?: true;
  target?: PreviewElement;
}

/** Match the whole selector only when the hit map can verify it; boxes cannot prove DOM ancestry or sibling order. */
function selectorKeys(selector: string): { tag?: string; id?: string; classes: string[]; names: string[] } | null {
  const last = clean(selector);
  if (!/^(?:[a-z][a-z0-9-]*|\*)?(?:[#.][\w-]+)*$/i.test(last)) return null;
  const tag = /^[a-z][a-z0-9-]*/i.exec(last)?.[0]?.toLowerCase();
  const names = [...last.matchAll(/[#.][\w-]+/g)].map(match => match[0]);
  return { tag, id: names.find(name => name.startsWith('#'))?.slice(1), classes: names.filter(name => name.startsWith('.')).map(name => name.slice(1)), names };
}

/**
 * Resolve only selectors the hit map can verify. Truncated maps, structural selectors, missing elements and ambiguous matches
 * keep the stored box with a neutral unverified hint. A verified target supplies both the pin and its label.
 * Older hit maps without id/class fields match labels that read as selectors.
 */
export function liveAnchor(comment: Pick<DesignComment, 'selector' | 'bbox'>, elements?: readonly PreviewElement[], elementsTruncated = false): LiveAnchor {
  const stored = comment.bbox;
  if (clean(comment.selector) === 'body') return { bbox: stored, moved: false };
  const keys = selectorKeys(comment.selector);
  if (!keys) return { bbox: stored, moved: false, unverified: true };
  if (!elements || elementsTruncated) return { bbox: stored, moved: false, unverified: true };
  if (!keys.tag && !keys.names.length) return { bbox: stored, moved: false, unverified: true };
  const withFields = elements.some(e => e.id !== undefined || e.classes !== undefined);
  // An id names one element in a document: when the hit map has it, that is the anchor, tag or not.
  if (withFields && keys.id !== undefined) {
    const byId = elements.filter(e => e.id === keys.id);
    if (byId.length) return anchorAt(byId, stored);
  }
  const candidates = elements.filter(e => (!keys.tag || clean(e.tag).toLowerCase() === keys.tag) && (
    withFields
      ? (keys.id === undefined || e.id === keys.id) && keys.classes.every(name => e.classes?.includes(name))
      : (!keys.names.length || keys.names.includes(clean(e.label)))
  ));
  return anchorAt(candidates, stored);
}

/** Prefer the candidate covering the stored box, then a sole match; never guess among displaced twins. */
function anchorAt(candidates: readonly PreviewElement[], stored: Bbox): LiveAnchor {
  const target = elementFor(candidates, stored) ?? (candidates.length === 1 ? candidates[0] : undefined);
  if (!target) return { bbox: stored, moved: false, unverified: true };
  const { bbox } = target;
  return { bbox, target, moved: bbox.x !== stored.x || bbox.y !== stored.y || bbox.width !== stored.width || bbox.height !== stored.height };
}

/** Replies the host cut from a comment's thread (`repliesTruncated` with `replyCount`): how many earlier ones the listing didn't send. */
export const earlierReplies = (comment: Pick<DesignComment, 'replies' | 'repliesTruncated' | 'replyCount'>): number =>
  comment.repliesTruncated === true && typeof comment.replyCount === 'number'
    ? Math.max(0, comment.replyCount - (comment.replies?.length ?? 0))
    : 0;

/** A selector's last step as a friendly kind ("header > h2.title" → "heading"), or "element" when it names no tag. */
export function selectorKind(selector: string): string {
  const steps = clean(selector).split(/[\s>+~]+/).filter(Boolean);
  const tag = /^[a-z][a-z0-9-]*/i.exec(steps[steps.length - 1] ?? '')?.[0];
  return tag ? elementRole(tag).replace(/-/g, ' ') : 'element';
}

/**
 * A comment row's target by name, as desktop's list names it: "Page" for a body pin; else the preview hit-map element
 * verified by its selector (`“Plans that grow with you” (heading)`); else the kind of element its selector ends in. Never a raw
 * selector, id or class, or coordinates.
 */
export function commentTarget(comment: Pick<DesignComment, 'selector' | 'bbox'>, elements?: readonly PreviewElement[], anchor = liveAnchor(comment, elements)): string {
  if (clean(comment.selector) === 'body') return 'Page';
  const hit = anchor.target;
  if (hit) return /^[#.]/.test(clean(hit.label)) ? elementRole(hit.tag) : friendlyTarget(hit.tag, hit.label);
  return selectorKind(comment.selector);
}

/** Where a board lives: its computer, project and task checkout. Same-named boards elsewhere keep their own shape. */
export interface AspectScope { device: string; projectId?: string; sessionId?: string }
/** The aspect (height / width) last drawn for each board, so a revisit reserves the right shape at once. */
const lastAspect = new Map<string, number>();
/** The most boards whose aspect is remembered. */
const MAX_REMEMBERED = 200;
const validAspect = (n: unknown): n is number => typeof n === 'number' && Number.isFinite(n) && n > 0;
// JSON, so a slash in a project or board name can't make two places share a key.
const aspectKey = (scope: AspectScope, board: string) => JSON.stringify([scope.device, scope.projectId ?? '', scope.sessionId ?? '', board]);

export function rememberAspect(scope: AspectScope, board: string, aspect: number): void {
  if (!validAspect(aspect)) return;
  const key = aspectKey(scope, board);
  lastAspect.delete(key);
  lastAspect.set(key, aspect);
  if (lastAspect.size > MAX_REMEMBERED) lastAspect.delete(lastAspect.keys().next().value as string);
}
export const rememberedAspect = (scope: AspectScope, board: string) => lastAspect.get(aspectKey(scope, board));

/**
 * The preview's aspect (height / width): the loaded image's, else the size the host reported for the render, else the
 * last one drawn for this board, else square.
 */
export function previewAspect(
  pixels: { width: number; height: number } | null | undefined,
  reported: { width?: number; height?: number } | null | undefined,
  remembered: number | undefined,
): number {
  if (pixels && validAspect(pixels.width) && validAspect(pixels.height)) return pixels.height / pixels.width;
  if (reported && validAspect(reported.width) && validAspect(reported.height)) return reported.height / reported.width;
  return validAspect(remembered) ? remembered : 1;
}

/** Verified phone access takes precedence even when other replies in the thread came from a file. */
export function replyAuthor(reply: Pick<CommentReply, 'author' | 'connectAccess'>, comment: Pick<DesignComment, 'repliesTrusted'>): string {
  if (reply.connectAccess === 'full') return 'Phone';
  if (reply.connectAccess === 'control' || reply.connectAccess === 'view') return 'From phone · unconfirmed';
  return comment.repliesTrusted === false ? 'From file' : reply.author === 'agent' ? 'Agent' : 'You';
}

/** Android's zoom steps, where the preview can't pinch. */
export const ZOOM_STEPS = [1, 2, 3] as const;
/** The step after `zoom`, wrapping back to fit. */
export const nextZoom = (zoom: number) => ZOOM_STEPS[(ZOOM_STEPS.indexOf(zoom as 1 | 2 | 3) + 1) % ZOOM_STEPS.length];

/** Leave room for the Zoom button and page scrolling, even for a tall board at 1×. */
export const androidPreviewHeight = (fittedHeight: number, windowHeight: number) => Math.min(fittedHeight, windowHeight / 2);
