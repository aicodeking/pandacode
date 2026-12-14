// Host calls for the `design` feature group (src-tauri/src/remote/methods/design.rs): the Design
// canvas's artboards in a project's or a task's checkout, a rendered preview of one, and comments
// pinned on it. See docs/remote-access.md, "Adding a method".
import { hostCall } from '../client.ts';
import { registerMethods } from '../rpc.ts';
import { assembleData, utf8Length, type DataPage } from '../../store/files.ts';
import { stripHidden } from '../../store/generative.ts';
import type { FileTarget } from './files.ts';
import { replyText } from '../../ui/design/reply.ts';

export const DESIGN_METHODS = registerMethods(['design.list', 'design.read', 'design.preview', 'design.comments', 'design.comment', 'design.resolve', 'design.reply'] as const);

export interface Artboard {
  name: string;
  size: number;
  /** The artboard's revision token (a fingerprint, not a time). */
  modified: number;
  /** When the file last changed, in ms since the epoch. Hosts that don't send it get no "Edited …" line. */
  editedAt?: number;
  /** Present when the computer could not read this artboard. */
  error?: string;
}
interface DesignTargetState {
  /** True when the target is an archived task. Older hosts do not send this. */
  archived?: boolean;
}
export interface DesignList extends DesignTargetState {
  artboards: Artboard[];
  /** Open comments per artboard name. */
  open: Record<string, number>;
  /** Whether the computer supports rendering previews (Chrome or Chromium headless). */
  preview: boolean;
  /** True when the design folder holds more artboards than the listing returns. */
  truncated?: boolean;
  /** Host notice explaining truncation or partial listing issues. */
  warning?: string;
}
export interface DesignPreviewOptions {
  theme?: 'light' | 'dark';
  width?: number;
}
export interface Bbox { x: number; y: number; width: number; height: number }
/** How much a Connect phone could do when it pinned or last re-statused a comment. */
export type ConnectAccess = 'view' | 'control' | 'full';
/** Who wrote a comment on the computer: the Studio (`desktop`) or an agent. */
export type CommentOrigin = 'desktop' | 'agent';
export interface DesignComment {
  id: string; artboard: string; selector: string; bbox: Bbox; text: string;
  status: 'open' | 'resolved'; createdAt: number; note?: string;
  /** False when the host cannot vouch for the note in comments.json. */
  noteTrusted?: boolean;
  /** Sent on phone pins only. */
  connectAccess?: ConnectAccess;
  /** Sent when a phone last resolved or reopened the comment. */
  statusConnectAccess?: ConnectAccess;
  /** Absent on phone pins and on comments written straight into comments.json. */
  origin?: CommentOrigin;
  /** Position in comments.json, sent by newer hosts on `design.comments` entries; absent from older hosts. */
  index?: number;
  /** The comment's thread, oldest first. */
  replies?: CommentReply[];
  /** False when the host cannot vouch for the replies' authors (they came in with comments.json): show them as "From file". */
  repliesTrusted?: boolean;
  /** True when the host omitted any replies from this slice. */
  repliesTruncated?: boolean;
  /** The thread's full reply count. */
  replyCount?: number;
  /** Zero-based position of the first reply in this slice. */
  replyOffset?: number;
  /** Exclusive offset to request for older replies, or null when all earlier replies were served. */
  nextBeforeReply?: number | null;
}
export interface CommentReply {
  /** Host-verified access for a phone reply, independent of the thread's repliesTrusted flag. */
  connectAccess?: ConnectAccess;
  id: string; author: 'user' | 'agent'; text: string; createdAt: number }
/** An element the host found on the rendered preview, in the artboard's CSS pixels, for naming a tap and re-anchoring pins. */
export interface PreviewElement {
  tag: string;
  /** The element's accessible label (its text, aria-label, alt or title): what a tap names. */
  label: string;
  bbox: Bbox;
  /** The element's `id`, when the host sends selector fields: a `#id` pin matches it, never the label. */
  id?: string;
  /** The element's classes, when the host sends selector fields: a `.class` pin matches them. */
  classes?: string[];
}

const ACCESS: readonly string[] = ['view', 'control', 'full'];
const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null && !Array.isArray(v);
const finite = (v: unknown): v is number => typeof v === 'number' && Number.isFinite(v);
/** The host's cap on replies per comment (`comments.rs`). */
const MAX_REPLIES = 100;
const replyOffsetInRange = (v: unknown): v is number => typeof v === 'number' && Number.isSafeInteger(v) && v >= 0 && v <= MAX_REPLIES;
/** Replies the host sent in the documented shape; anything else is dropped. */
function cleanReplies(raw: unknown): CommentReply[] | undefined {
  if (!Array.isArray(raw)) return undefined;
  const replies = raw.slice(0, MAX_REPLIES).flatMap((r): CommentReply[] =>
    isRecord(r) && typeof r.id === 'string' && (r.author === 'user' || r.author === 'agent') && typeof r.text === 'string' && finite(r.createdAt)
      ? [{ id: r.id, author: r.author, text: r.text, createdAt: r.createdAt,
        ...(typeof r.connectAccess === 'string' && ACCESS.includes(r.connectAccess) ? { connectAccess: r.connectAccess as ConnectAccess } : {}),
      }] : []);
  return replies.length ? replies : undefined;
}
const validBbox = (b: unknown): b is Bbox => isRecord(b) && finite(b.x) && finite(b.y) && finite(b.width) && finite(b.height) && b.width >= 0 && b.height >= 0;
/** The most elements a preview's hit map keeps. */
const MAX_PREVIEW_ELEMENTS = 2000;
/** The longest id or class name an element keeps. */
const MAX_SELECTOR_NAME = 200;
/** The most classes an element keeps. */
const MAX_CLASSES = 100;
/** An id or class name as a selector can quote it: hidden characters dropped, trimmed, and nothing when whitespace or nothing is left. */
const cleanName = (v: unknown): string | undefined => {
  if (typeof v !== 'string') return undefined;
  const name = stripHidden(v).trim();
  return name && !/\s/.test(name) ? name : undefined;
};
/** The element's classes as the host sends them: a list, or one whitespace-separated string; anything else is absent. */
const cleanClasses = (v: unknown): string[] | undefined => {
  const items = Array.isArray(v) ? v : typeof v === 'string' ? [v] : [];
  const names = items.flatMap(item => typeof item === 'string' ? item.split(/\s+/) : []).flatMap(n => {
    const name = cleanName(n);
    return name ? [name] : [];
  });
  const classes = [...new Set(names.map(c => c.slice(0, MAX_SELECTOR_NAME)))].slice(0, MAX_CLASSES);
  return classes.length ? classes : undefined;
};
/** A preview's hit map, keeping only well-formed elements; each keeps its selector fields (`id`, `classes`) only in the documented shape. */
export function cleanElements(raw: unknown): PreviewElement[] | undefined {
  if (!Array.isArray(raw)) return undefined;
  const elements = raw.slice(0, MAX_PREVIEW_ELEMENTS).flatMap((e): PreviewElement[] => {
    if (!isRecord(e) || typeof e.tag !== 'string' || !e.tag.trim() || typeof e.label !== 'string' || !validBbox(e.bbox)) return [];
    const id = typeof e.id === 'string' ? cleanName(e.id.slice(0, MAX_SELECTOR_NAME)) : undefined;
    const classes = cleanClasses(e.classes);
    return [{
      tag: e.tag, label: e.label, bbox: { x: e.bbox.x, y: e.bbox.y, width: e.bbox.width, height: e.bbox.height },
      ...(id ? { id } : {}), ...(classes ? { classes } : {}),
    }];
  });
  return elements.length ? elements : undefined;
}
const ORIGINS: readonly string[] = ['desktop', 'agent'];
/** Keeps the optional enum fields only when the host sent a value this app knows, and `index` only as a non-negative integer. */
export function cleanComment(raw: DesignComment): DesignComment {
  const { connectAccess, statusConnectAccess, origin, index, noteTrusted, replies: rawReplies, repliesTrusted, repliesTruncated, replyCount, replyOffset, nextBeforeReply, ...rest } = raw;
  const replies = cleanReplies(rawReplies);
  return {
    ...rest,
    ...(typeof noteTrusted === 'boolean' ? { noteTrusted } : {}),
    ...(replies ? { replies } : {}),
    ...(typeof repliesTrusted === 'boolean' ? { repliesTrusted } : {}),
    ...(typeof repliesTruncated === 'boolean' ? { repliesTruncated } : {}),
    ...(typeof replyCount === 'number' && Number.isSafeInteger(replyCount) && replyCount >= 0 ? { replyCount } : {}),
    ...(replyOffsetInRange(replyOffset) ? { replyOffset } : {}),
    ...(nextBeforeReply === null || replyOffsetInRange(nextBeforeReply) ? { nextBeforeReply } : {}),
    ...(typeof index === 'number' && Number.isSafeInteger(index) && index >= 0 ? { index } : {}),
    ...(typeof connectAccess === 'string' && ACCESS.includes(connectAccess) ? { connectAccess } : {}),
    ...(typeof statusConnectAccess === 'string' && ACCESS.includes(statusConnectAccess) ? { statusConnectAccess } : {}),
    ...(typeof origin === 'string' && ORIGINS.includes(origin) ? { origin } : {}),
  };
}
const cleanArtboard = ({ editedAt, ...rest }: Artboard): Artboard =>
  ({ ...rest, ...(typeof editedAt === 'number' && Number.isFinite(editedAt) && editedAt > 0 ? { editedAt } : {}) });
export interface DesignComments extends DesignTargetState {
  comments: DesignComment[];
  /** The host omitted comments or replies. Older hosts only send this flag. */
  truncated: boolean;
  /** True when the host has more comments in this listing. */
  hasMore?: boolean;
  /** The next listing cursor in the host's sort order, or null on the final page. */
  nextAfterIndex?: number | null;
  /** Host notice when comments.json is damaged or had skipped entries. */
  warning?: string;
  checkout?: string;
  commentsModified?: number;
  /** True when comments.json is unreadable and comment edits are paused. */
  corrupt?: boolean;
}
export type PreviewRevision = { checkoutId?: string; modified?: number; renderRevision?: string };
export type PinRevision = PreviewRevision & { checkoutId: string; renderRevision: string };
/** A rendered artboard: a `data:` PNG, its pixels per CSS pixel and the rendered revision. */
export interface DesignPreview extends PreviewRevision, DesignTargetState {
  uri: string;
  scale: number;
  /** The rendered artboard's size in CSS pixels, when the host reports it: the screen reserves its aspect before the image loads. */
  width?: number;
  height?: number;
  /** Elements on the render, when the host sends a hit map: a tap names the one under it. */
  elements?: PreviewElement[];
  /** The host omitted hit-map entries, so selector matches cannot prove an anchor's identity. */
  elementsTruncated?: boolean;
}
export type DesignPreviewPage = DataPage & PreviewRevision & DesignTargetState & { scale?: number; width?: number; height?: number; elements?: unknown; elementsTruncated?: boolean };

export const hasPinRevision = (preview: PreviewRevision | undefined): preview is PinRevision =>
  !!preview?.checkoutId && !!preview.renderRevision;

export const samePreviewRevision = (first: PreviewRevision, second: PreviewRevision) =>
  first.checkoutId === second.checkoutId && first.modified === second.modified && first.renderRevision === second.renderRevision;

/** Connect sends write failures as messages. A missing artboard also invalidates its pin. */
export const isPinRevisionConflict = (error: unknown) => error instanceof Error
  && /^(?:(?:Design |The )?checkout changed\b|(?:This |The )?artboard(?: layout| preview)? changed\b|No artboard named\b)/i.test(error.message);

const target = (t: FileTarget) => (t.sessionId ? { sessionId: t.sessionId } : { projectId: t.projectId });

export const listDesigns = (deviceId: string, t: FileTarget) => hostCall<DesignList>(deviceId, 'design.list', target(t))
  .then(list => ({ ...list, artboards: Array.isArray(list.artboards) ? list.artboards.map(cleanArtboard) : [] }));

export const COMMENTS_CHANGED_DURING_DOWNLOAD = 'Comments changed during download. Refresh comments.';

type CommentListOptions = { afterIndex?: number; limit?: number; expectedCommentsModified?: number };
type CommentThreadOptions = { commentId: string; beforeReply?: number; expectedCommentsModified?: number };

function fetchComments(deviceId: string, t: FileTarget, artboard: string | undefined, options: CommentListOptions | CommentThreadOptions) {
  return hostCall<DesignComments>(deviceId, 'design.comments', {
    ...target(t), ...(artboard ? { artboard } : {}), ...options,
  }).then(({ hasMore, nextAfterIndex, ...reply }): DesignComments => ({
    ...reply,
    truncated: reply.truncated === true,
    ...(typeof hasMore === 'boolean' ? { hasMore } : {}),
    ...(nextAfterIndex === null || (typeof nextAfterIndex === 'number' && Number.isSafeInteger(nextAfterIndex) && nextAfterIndex >= 0)
      ? { nextAfterIndex } : {}),
    comments: Array.isArray(reply.comments) ? reply.comments.filter(isRecord).map(cleanComment) : [],
  }));
}

/** Comments on one artboard (or all when omitted). Pass the host's cursor and the first page's revision to continue. */
export const listComments = (deviceId: string, t: FileTarget, artboard?: string, options: CommentListOptions = {}) =>
  fetchComments(deviceId, t, artboard, options);

/** Pages of one listing joined in order, each comment once (a refreshed page can repeat one). */
export function mergeCommentPages(pages: readonly (readonly DesignComment[])[]): DesignComment[] {
  const seen = new Set<string>();
  return pages.flat().filter(comment => !seen.has(comment.id) && (seen.add(comment.id), true));
}

/** One thread's replies before the host's exclusive offset. Older hosts may return the whole listing. */
export const listReplies = (deviceId: string, t: FileTarget, artboard: string | undefined, commentId: string, beforeReply?: number, expectedCommentsModified?: number) =>
  fetchComments(deviceId, t, artboard, { commentId, beforeReply, expectedCommentsModified })
    .then(reply => reply.comments.find(comment => comment.id === commentId));

/** The artboard rendered on the computer, fetched in pages. */
export async function previewArtboard(
  deviceId: string,
  t: FileTarget,
  name: string,
  options?: DesignPreviewOptions,
): Promise<DesignPreview> {
  const extra = {
    ...(options?.theme !== undefined ? { theme: options.theme } : {}),
    ...(options?.width !== undefined ? { width: options.width } : {}),
  };
  let scale = 1;
  let key: string | undefined;
  const metadata: PreviewRevision & DesignTargetState & Pick<DesignPreview, 'width' | 'height' | 'elements' | 'elementsTruncated'> = {};
  const uri = await assembleData(async offset => {
    const params = { ...target(t), name, offset, ...extra, ...(key ? { key } : {}) };
    const page = await hostCall<DesignPreviewPage>(deviceId, 'design.preview', params, { background: true, timeoutMs: 40_000 });
    if (offset === 0) {
      if (typeof page.scale === 'number' && page.scale > 0) scale = page.scale;
      if (typeof page.key === 'string' && page.key.length > 0) key = page.key;
      if (typeof page.checkoutId === 'string') metadata.checkoutId = page.checkoutId;
      if (typeof page.modified === 'number') metadata.modified = page.modified;
      if (typeof page.renderRevision === 'string') metadata.renderRevision = page.renderRevision;
      if (typeof page.archived === 'boolean') metadata.archived = page.archived;
      if (finite(page.width) && page.width > 0 && finite(page.height) && page.height > 0) {
        metadata.width = page.width;
        metadata.height = page.height;
      }
      const elements = cleanElements(page.elements);
      if (elements) metadata.elements = elements;
      if (typeof page.elementsTruncated === 'boolean') metadata.elementsTruncated = page.elementsTruncated;
    }
    return page;
  });
  return { uri, scale, ...metadata };
}

/** The computer's comment limit (`MAX_COMMENT_BYTES` in src-tauri/src/design/mod.rs): UTF-8 bytes of the
 *  trimmed text, so 1,500 CJK letters or 1,000 emoji are already over it. */
export const MAX_COMMENT_BYTES = 4000;
/** The composer shows what is left once this few bytes remain. */
const COMMENT_BYTES_HINT = 400;

export interface CommentLimit { bytes: number; remaining: number; over: boolean; hint?: string }
/** The trimmed comment against the computer's byte limit, with a hint near or past it. */
export function commentLimit(text: string): CommentLimit {
  const bytes = utf8Length(text.trim());
  const remaining = MAX_COMMENT_BYTES - bytes;
  if (remaining < 0) {
    return { bytes, remaining, over: true, hint: `${-remaining} ${-remaining === 1 ? 'byte' : 'bytes'} over the ${MAX_COMMENT_BYTES}-byte limit. Emoji and many non-Latin letters count as several bytes each.` };
  }
  return { bytes, remaining, over: false, ...(remaining <= COMMENT_BYTES_HINT ? { hint: `${remaining} ${remaining === 1 ? 'byte' : 'bytes'} left` } : {}) };
}

/** A reply as the host checks it: the cleaned text (`replyText`, what `replyToComment` sends) against the byte limit,
 *  so the box's count and the send path's check always agree. */
export function replyLimit(text: string): { body: string; limit: CommentLimit } {
  const body = replyText(text);
  return { body, limit: commentLimit(body) };
}

/** A pin at (`x`, `y`) in the artboard's CSS pixels. */
export const addComment = (deviceId: string, t: FileTarget, artboard: string, x: number, y: number, text: string, expected: PinRevision) =>
  hostCall<{ comment: DesignComment }>(deviceId, 'design.comment', {
    ...target(t), artboard, x, y, text, expectedCheckout: expected.checkoutId, expectedRenderRevision: expected.renderRevision,
    ...(expected.modified !== undefined ? { expectedModified: expected.modified } : {}),
  }).then(r => cleanComment(r.comment));

export const setCommentStatus = (
  deviceId: string,
  t: FileTarget,
  commentId: string,
  status: DesignComment['status'],
  expectedCheckout: string,
  expectedCommentsModified?: number,
) => hostCall<{ comment: DesignComment }>(deviceId, 'design.resolve', {
  ...target(t), commentId, status, expectedCheckout,
  ...(expectedCommentsModified !== undefined ? { expectedCommentsModified } : {}),
}).then(r => cleanComment(r.comment));

/** A reply on comment `commentId` from this phone (Control or Full). Hidden characters are dropped before it goes. */
export const replyToComment = (
  deviceId: string,
  t: FileTarget,
  commentId: string,
  text: string,
  expectedCheckout: string,
  expectedCommentsModified: number,
) => hostCall<{ comment: DesignComment }>(deviceId, 'design.reply', {
  ...target(t), commentId, text: replyText(text), expectedCheckout, expectedCommentsModified,
}).then(r => cleanComment(r.comment));
