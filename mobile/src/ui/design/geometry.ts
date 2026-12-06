// Pure geometry and ordering for the Design viewer (src/app/design.tsx): the preview is a PNG the
// computer rendered at `scale` pixels per CSS pixel and the phone shows at `shownWidth` points, so
// a tap maps to the artboard's CSS pixels (what a comment stores) and a comment's box maps back to
// a pin. No React Native here, so tests/design.test.ts runs it in node.
import type { Bbox, ConnectAccess, DesignComment } from '../../connect/api/design.ts';

export type { ConnectAccess };

export interface PreviewSize { width: number; height: number; scale: number }
export interface Point { x: number; y: number }

/** CSS pixels per shown point. */
const cssPerPoint = (size: PreviewSize, shownWidth: number) => size.width / shownWidth / size.scale;

/** A tap on the shown preview → the artboard's CSS pixels, rounded and kept on the artboard. */
export function tapToArtboard(tap: Point, size: PreviewSize, shownWidth: number): Point {
  if (!(shownWidth > 0) || !(size.width > 0) || !(size.scale > 0)) return { x: 0, y: 0 };
  const ratio = cssPerPoint(size, shownWidth);
  const clamp = (n: number, max: number) => Math.round(Math.min(Math.max(n, 0), max));
  return { x: clamp(tap.x * ratio, size.width / size.scale), y: clamp(tap.y * ratio, size.height / size.scale) };
}

/**
 * Where a comment's pin sits on the shown preview, as on desktop (design-canvas-frames.ts `commentMarksHtml`): at its
 * box's top-left corner, kept `inset` points inside the preview so the whole disc shows. Null when the box falls
 * outside the rendered preview (the row says "Outside preview" instead). Phone body pins store a 24×24 box
 * around the tap: use its centre so posting keeps the draft anchor. Element pins keep the desktop anchor.
 */
export function pinPoint(bbox: Bbox, size: PreviewSize, shownWidth: number, inset = 0, comment?: Pick<DesignComment, 'selector' | 'connectAccess'>): Point | null {
  if (!(shownWidth > 0) || !(size.width > 0) || !(size.scale > 0)) return null;
  const ratio = cssPerPoint(size, shownWidth);
  const x = bbox.x / ratio, y = bbox.y / ratio;
  const right = (bbox.x + bbox.width) / ratio, bottom = (bbox.y + bbox.height) / ratio;
  const shownHeight = (size.height / size.width) * shownWidth;
  if (![x, y, right, bottom].every(Number.isFinite) || x > shownWidth || y > shownHeight || right < 0 || bottom < 0) return null;
  const clamp = (n: number, max: number) => Math.min(Math.max(n, Math.min(inset, max / 2)), Math.max(max - inset, max / 2));
  const offset = comment?.connectAccess && comment.selector === 'body' && bbox.width === 24 && bbox.height === 24 ? 12 / ratio : 0;
  return { x: clamp(x + offset, shownWidth), y: clamp(y + offset, shownHeight) };
}

/** The row's label for a comment whose box the rendered preview doesn't reach. */
export const OUTSIDE_PREVIEW = 'Outside preview';

/** The row's warning when the comment's element can't be found on the current preview: the pin may sit where it no longer is. */
export const MOVED_SINCE_COMMENT = 'Moved since comment';
export const UNVERIFIED_ANCHOR = 'Anchor not verified on phone';

/** comments.json order: by host `index` when both have one, indexed before unindexed, else oldest first. */
function fileOrder(a: DesignComment, b: DesignComment): number {
  const ai = a.index, bi = b.index;
  if (ai !== undefined && bi !== undefined) return ai - bi || a.createdAt - b.createdAt;
  if (ai !== undefined) return -1;
  if (bi !== undefined) return 1;
  return a.createdAt - b.createdAt;
}

/**
 * Pin numbers as desktop shows them: 1 + the comment's place in comments.json, across every artboard and both
 * statuses, so a number never shifts when another comment is resolved or reopened. The host lists newest first but
 * gives each comment its file `index`; an older host sends none, so oldest first stands in for the file's append
 * order there (and after any indexed ones).
 */
export function commentNumbers(comments: readonly DesignComment[]): Map<string, number> {
  return new Map([...comments].sort(fileOrder).map((c, i) => [c.id, (c.index ?? i) + 1]));
}

/** True when a comment's stored `artboard` is the board the screen was opened on. A route naming `home.html` matches
 *  only that spelling; a bare stem (`home`, `Home`) matches its `.html` file ignoring case, as the host resolves it. */
export function onBoard(artboard: string, route: string): boolean {
  if (artboard === route) return true;
  return !route.endsWith('.html') && artboard.toLowerCase() === `${route}.html`.toLowerCase();
}

/** One artboard's comments as the viewer lists them, open first then oldest, with desktop's thread-wide numbers. */
export function threadOrder(comments: readonly DesignComment[], artboard: string): (DesignComment & { number: number })[] {
  const numbers = commentNumbers(comments);
  return comments
    .filter(c => onBoard(c.artboard, artboard))
    .sort((a, b) => Number(a.status === 'resolved') - Number(b.status === 'resolved') || a.createdAt - b.createdAt)
    .map(c => ({ ...c, number: numbers.get(c.id) ?? 0 }));
}

/** A pin's and row's accessible name, e.g. "Comment 2: Make the button bigger" or "Comment 3, resolved: …". */
export const commentLabel = (comment: { number: number; text: string; status?: DesignComment['status'] }) =>
  `Comment ${comment.number}${comment.status === 'resolved' ? ', resolved' : ''}: ${comment.text}`;

type NumberedComment = ReturnType<typeof threadOrder>[number];
type PinGroup = { at: Point; comments: NumberedComment[]; kind: DesignComment['status']; selected: boolean };

/** Overlapping tap areas share a button. Coordinates are on the drawn preview before native pinch zoom. */
export function groupPins(
  thread: readonly NumberedComment[], pointOf: (comment: NumberedComment) => Point | null,
  selected: string | null, tapTarget: number, pinchZoom = 1,
): PinGroup[] {
  const byNumber = (a: NumberedComment, b: NumberedComment) => a.number - b.number || a.id.localeCompare(b.id);
  const remaining = new Set([...thread].sort(byNumber).flatMap(comment => {
    const at = pointOf(comment);
    return at ? [{ at, comment }] : [];
  }));
  const distance = tapTarget / pinchZoom;
  const groups: PinGroup[] = [];
  for (const first of remaining) {
    remaining.delete(first);
    // Follow chains of overlapping hit rectangles, keeping the lowest-numbered pin as the anchor.
    const members = [first];
    for (const { at } of members) {
      for (const next of remaining) {
        if (Math.abs(at.x - next.at.x) < distance && Math.abs(at.y - next.at.y) < distance) {
          remaining.delete(next);
          members.push(next);
        }
      }
    }
    const comments = members.map(member => member.comment).sort(byNumber);
    groups.push({
      at: first.at, comments,
      kind: comments.some(c => c.status === 'open') ? 'open' : 'resolved',
      selected: comments.some(c => c.id === selected),
    });
  }
  // Draw resolved groups first and selection last within each status.
  return groups.sort((a, b) =>
    Number(a.kind === 'open') - Number(b.kind === 'open') || Number(a.selected) - Number(b.selected));
}

export const pinGroupLabel = (comments: readonly NumberedComment[]) =>
  comments.length === 1 ? commentLabel(comments[0]) : `${comments.length} comments: ${comments.map(c => c.number).join(', ')}`;

/** Whether "Hide resolved" is on per board, for this app session only (default: show). */
const hiddenResolved = new Set<string>();
export const resolvedHidden = (board: string) => hiddenResolved.has(board);
export function setResolvedHidden(board: string, hide: boolean): void {
  if (hide) hiddenResolved.add(board); else hiddenResolved.delete(board);
}

/** "home.html" → "home". */
export const artboardTitle = (name: string) => name.replace(/\.html$/, '');

/** "just now", "4 min ago", "2 h ago", "3 d ago", as desktop's `relativeTime` (design-canvas-rail.ts). */
export function relativeTime(at: number, now: number): string {
  const seconds = Math.max(0, Math.round((now - at) / 1000));
  if (seconds < 45) return 'just now';
  const minutes = Math.max(1, Math.round(seconds / 60));
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.round(minutes / 60);
  return hours < 24 ? `${hours} h ago` : `${Math.round(hours / 24)} d ago`;
}

/** The artboard row's subtitle: when it was last edited (hosts that send `editedAt`) and its open comments. */
export function artboardSubtitle(open: number, editedAt: number | undefined, now = Date.now()): string {
  const edited = editedAt !== undefined && Number.isFinite(editedAt) && editedAt > 0 ? `Edited ${relativeTime(editedAt, now)}` : '';
  const comments = open > 0 ? `${open} open` : edited ? '' : 'No open comments';
  return [edited, comments].filter(Boolean).join(' · ');
}

/** The comments drawn as pins on the preview: only open ones, as desktop's `commentMarksHtml` draws them. Resolved
 *  comments stay in the list (unless hidden there) but leave the preview. */
export const pinnedComments = <T extends Pick<DesignComment, 'status'>>(thread: readonly T[]): T[] =>
  thread.filter(c => c.status === 'open');

/** The list's label for an unconfirmed phone pin, as desktop Design words it. */
export const UNCONFIRMED_PHONE_PIN = 'From phone · unconfirmed';

/** A pin from a phone below Full access: desktop marks it and agents treat it as unconfirmed feedback. */
export const isUnconfirmedPhonePin = (comment: { connectAccess?: ConnectAccess | string }) =>
  comment.connectAccess === 'view' || comment.connectAccess === 'control';

/** The list's label for an open comment a phone below Full access reopened. */
export const UNCONFIRMED_PHONE_REOPEN = 'Reopened from phone · unconfirmed';

/** An open comment whose last status change came from a phone below Full access. */
export const isUnconfirmedPhoneReopen = (comment: { status?: string; statusConnectAccess?: ConnectAccess | string }) =>
  comment.status === 'open' && (comment.statusConnectAccess === 'view' || comment.statusConnectAccess === 'control');

/**
 * Who wrote a comment, as desktop's Comments list names them: You (the Studio), Agent, or Phone. A comment with no
 * recorded origin that no phone pinned was written straight into comments.json: "From file". Unconfirmed phone pins
 * carry their own label instead.
 */
export function commentAuthor(comment: Pick<DesignComment, 'origin' | 'connectAccess'>): string {
  if (comment.connectAccess) return isUnconfirmedPhonePin(comment) ? '' : 'Phone';
  return comment.origin === 'agent' ? 'Agent' : comment.origin === 'desktop' ? 'You' : 'From file';
}

/**
 * A comment row's subtitle: the unconfirmed-phone labels or its author, whether the preview shows it, whether its
 * element moved or could not be verified (target.ts `liveAnchor`), and its target by name (target.ts `commentTarget`,
 * never a selector or coordinates). The agent's note is its own message row.
 */
export function commentSubtitle(comment: DesignComment, target: string, outsidePreview = false, movedSince = false, unverified = false): string {
  return [
    isUnconfirmedPhonePin(comment) ? UNCONFIRMED_PHONE_PIN : commentAuthor(comment),
    isUnconfirmedPhoneReopen(comment) ? UNCONFIRMED_PHONE_REOPEN : '',
    outsidePreview ? OUTSIDE_PREVIEW : '',
    unverified ? UNVERIFIED_ANCHOR : movedSince ? MOVED_SINCE_COMMENT : '',
    target,
  ].filter(Boolean).join(' · ');
}

/** The composer's secondary line: where the new pin sits on the artboard. */
export const draftWhere = (at: Point) => `x ${at.x}, y ${at.y}`;

/**
 * The preview's scroll offset that centres a pin, kept inside the content. `at` is the pin on the unzoomed
 * drawn preview, `zoom` the pinch zoom (1 when the content is already drawn at its zoomed size), `view` the
 * visible window and `content` the drawn content before pinch zoom.
 */
export function pinScrollOffset(at: Point, zoom: number, view: { width: number; height: number }, content: { width: number; height: number }): Point {
  const z = zoom > 0 && Number.isFinite(zoom) ? zoom : 1;
  const centre = (pin: number, window: number, length: number) =>
    Math.round(Math.min(Math.max(pin * z - window / 2, 0), Math.max(length * z - window, 0)));
  return { x: centre(at.x, view.width, content.width), y: centre(at.y, view.height, content.height) };
}
