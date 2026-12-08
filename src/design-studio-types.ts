/** The shared on-disk and IPC contract for .pandacode/design/. */
import HIDDEN_TEXT_TABLES from '../shared/design-hidden-text.json' with { type: 'json' };
/** An unreadable artboard still carries its file metadata revision for guarded deletion. */
export type Artboard = { name: string; path: string; size: number; modified: number; placement?: BoardPlacement; error?: string };
/** `name`: the stored file name a case-variant request resolved to (native `ArtboardSnapshot.name`). */
export interface ArtboardSnapshot { name?: string; html: string; size: number; modified: number; checkoutId?: string }
export type Bbox = { x: number; y: number; width: number; height: number };
export type CommentPinRevision = { expectedBoardModified: number; expectedCanvasModified?: number; expectedSystemModified: number };
export type CommentReply = { id: string; author: 'user' | 'agent'; text: string; createdAt: number; connectAccess?: ConnectAccess };
/** How much a Connect phone could do when it pinned a comment (native stores it on phone pins only). Agents treat a
 *  pin below `full` as unconfirmed feedback; a comment without it came from this computer. */
export type ConnectAccess = 'view' | 'control' | 'full';
/** Where a comment was written (native stamps it): `desktop` for the Studio on this computer, `agent` for an agent's
 *  tool call. Absent on a comment that came in with the file (written by hand or by an older build): its author is unknown. */
export type CommentOrigin = 'desktop' | 'agent';
export type DesignComment = {
  id: string; artboard: string; selector: string; bbox: Bbox; text: string;
  status: 'open' | 'resolved'; createdAt: number; note?: string; replies?: CommentReply[]; connectAccess?: ConnectAccess;
  origin?: CommentOrigin;
  /** The Connect access of the phone that last resolved or reopened it (native `status_connect_access`); absent when
   *  this computer (the Studio or an agent) set the status last. */
  statusConnectAccess?: ConnectAccess;
  /** Read-only: false when the note exists but the host could not verify its author. */
  noteTrusted?: boolean;
  /** Read-only, set by the host on a read: false when the replies' authors could not be verified (they came in with the
   *  file, not through the Studio or an agent tool), so they show as "From file" and agents treat them as unverified.
   *  Never written back. */
  repliesTrusted?: boolean;
};
/** A comment pinned from a Connect phone with less than Full access: shown and sent as unconfirmed phone feedback. */
export const isUnconfirmedPhonePin = (comment: Pick<DesignComment, 'connectAccess'>): boolean =>
  comment.connectAccess === 'view' || comment.connectAccess === 'control';
/** A comment that came in with comments.json, neither a phone pin nor stamped by the Studio or an agent: its author is
 *  unknown, so agents confirm it with the user before acting on it. */
export const isFileOriginComment = (comment: Pick<DesignComment, 'connectAccess' | 'origin'>): boolean =>
  !comment.connectAccess && comment.origin !== 'desktop' && comment.origin !== 'agent';
/** An open comment a Connect phone below Full access reopened, as native `Comment::unconfirmed_phone_reopen` (agents see
 *  it as `unconfirmedPhoneReopen`): nobody with Full access confirmed it still needs work. */
export const isUnconfirmedPhoneReopen = (comment: Pick<DesignComment, 'status' | 'statusConnectAccess'>): boolean =>
  comment.status === 'open' && comment.statusConnectAccess !== undefined && comment.statusConnectAccess !== null && comment.statusConnectAccess !== 'full';
/** `corrupt`: `comments.json` is unreadable as a list (`comments` is then empty); comment mutations are refused until a
 *  full save with the unreadable file's `modified` (the Studio's Reset comments) replaces it. `warning`: entries were
 *  skipped (`COMMENTS_SKIPPED_WARNING`) or the file is unreadable. */
export interface CommentsSnapshot { comments: DesignComment[]; modified: number; checkoutId?: string; corrupt?: boolean; warning?: string }
/** The warning a comments read carries when it skipped entries that are not valid comments (they stay in the file). */
export const COMMENTS_SKIPPED_WARNING = 'Some entries in comments.json are not valid comments and were skipped.';
/** The warning a comments read carries when `comments.json` is not a readable list. */
export const COMMENTS_CORRUPT_WARNING = 'comments.json is unreadable. Reset comments in Design to start a new list.';

/** Characters that render as nothing yet can steer what an agent or a reviewer reads, as native
 *  `design::disallowed_invisible` (src-tauri/src/design/mod.rs), spelled out codepoint by codepoint so no engine's
 *  Unicode tables change the answer: the format (`Cf`) characters, with the contextual exceptions of `contextuallyAllowed`.
 *  This includes soft hyphens, zero-width spaces, bidi embeddings, overrides, isolates and marks, word joiners,
 *  the BOM and the tag block; both variation selector ranges; blank letters and separators (`HIDDEN_BLANKS`); and the C0
 *  and C1 controls. */
const HIDDEN_FORMAT = '\\u00AD\\u0600-\\u0605\\u061C\\u06DD\\u070F\\u0890-\\u0891\\u08E2\\u17B4\\u17B5\\u180E\\u200B-\\u200F'
  + '\\u202A-\\u202E\\u2060-\\u206F\\uFEFF\\uFFF0-\\uFFFB\\u{110BD}\\u{110CD}\\u{13430}-\\u{1343F}'
  + '\\u{1BCA0}-\\u{1BCA3}\\u{1D173}-\\u{1D17A}\\u{E0000}-\\u{E0FFF}';
const VARIATION_SELECTORS = '\\uFE00-\\uFE0F';
/** Blank-rendering letters and separators the native `HIDDEN_TEXT` refuses too, whatever `allowNewlines` says: the line
 *  and paragraph separators, the combining grapheme joiner, the Hangul fillers, the Mongolian free variation selectors
 *  and the blank Braille pattern. */
const HIDDEN_BLANKS = '\\u2028\\u2029\\u034F\\u115F\\u1160\\u3164\\uFFA0\\u180B-\\u180D\\u180F\\u2800';
/** C0 and C1 controls; tab, line feed and carriage return pass only in multiline text (`allowNewlines`). */
const CONTROLS = '\\u0000-\\u0008\\u000B\\u000C\\u000E-\\u001F\\u007F-\\u009F';
const LINE_CONTROLS = '\\u0009\\u000A\\u000D';
const hiddenClass = (allowNewlines: boolean): string =>
  `[${HIDDEN_FORMAT}${VARIATION_SELECTORS}${HIDDEN_BLANKS}${CONTROLS}${allowNewlines ? '' : LINE_CONTROLS}]`;
const HIDDEN_LINE = new RegExp(hiddenClass(false), 'u'), HIDDEN_MULTILINE = new RegExp(hiddenClass(true), 'u');
const HIDDEN_LINE_ALL = new RegExp(hiddenClass(false), 'gu'), HIDDEN_MULTILINE_ALL = new RegExp(hiddenClass(true), 'gu');
/** Unicode 17.0 Extended_Pictographic, Regional_Indicator and Emoji_Modifier, plus U+20E3: merged ranges shared with
 *  the native ZWJ check (shared/design-hidden-text.json), independently of browser Unicode versions. */
const EMOJI_JOIN_NEIGHBORS: readonly (readonly [number, number])[] = HIDDEN_TEXT_TABLES.emojiJoinNeighbors as [number, number][];
function isEmojiJoinNeighbor(cp: number | undefined): boolean {
  return cp !== undefined && EMOJI_JOIN_NEIGHBORS.some(([first, last]) => cp >= first && cp <= last);
}
/** Letters of the scripts whose shaping uses ZWNJ/ZWJ (Arabic, Syriac, Thaana, N'Ko, Indic, Tibetan, Myanmar, Khmer,
 *  Mongolian, Brahmic scripts, Adlam): `joinerScripts` in shared/design-hidden-text.json, as native and benchmark. */
const JOINER_SCRIPTS: readonly (readonly [number, number])[] = HIDDEN_TEXT_TABLES.joinerScripts as [number, number][];
/** A visible scalar: not whitespace and not hidden on its own (native `visible_base`). */
const visibleBase = (scalar: string | undefined): boolean => scalar !== undefined && !/\s/u.test(scalar) && !HIDDEN_MULTILINE.test(scalar);
const joiningLetter = (scalar: string | undefined): boolean => {
  if (!visibleBase(scalar)) return false;
  const cp = scalar!.codePointAt(0)!;
  return JOINER_SCRIPTS.some(([first, last]) => cp >= first && cp <= last);
};
const isSelector = (scalar: string | undefined): boolean => scalar === '\uFE0E' || scalar === '\uFE0F';
const isEmoji = (scalar: string | undefined): boolean => isEmojiJoinNeighbor(scalar?.codePointAt(0));
/** Native `contextually_allowed` (and the benchmark's `contextuallyAllowed`): a presentation selector after a visible
 *  base, ZWJ between emoji (the left one may carry its selector), ZWNJ/ZWJ between letters of a joining script, and a
 *  soft hyphen inside a word of multiline text. */
function contextuallyAllowed(scalars: string[], index: number, allowNewlines: boolean): boolean {
  const scalar = scalars[index], previous = scalars[index - 1], next = scalars[index + 1];
  if (isSelector(scalar)) return visibleBase(previous);
  if (scalar === '\u200D' || scalar === '\u200C') {
    const emojiLeft = isEmoji(previous) || (isSelector(previous) && isEmoji(scalars[index - 2]));
    return (scalar === '\u200D' && emojiLeft && isEmoji(next)) || (joiningLetter(previous) && joiningLetter(next));
  }
  if (scalar === '\u00AD') return allowNewlines && visibleBase(previous) && visibleBase(next);
  return false;
}
/** The scalars whose answer depends on their neighbours (`contextuallyAllowed`). */
const CONTEXTUAL = /[\u00AD\u200C\u200D\uFE0E\uFE0F]/u;
function hiddenScalar(hidden: RegExp, allowNewlines: boolean, scalar: string, index: number, scalars: string[]): boolean {
  return hidden.test(scalar) && !contextuallyAllowed(scalars, index, allowNewlines);
}
/** Whether `value` carries a hidden character. `allowNewlines`: multiline text (comment bodies, notes, replies, rules)
 *  where tab, line feed and carriage return are content; single-line fields (names, selectors, labels, values) refuse them. */
export function hasHiddenText(value: string, allowNewlines = false): boolean {
  const hidden = allowNewlines ? HIDDEN_MULTILINE : HIDDEN_LINE;
  if (!CONTEXTUAL.test(value)) return hidden.test(value);
  return [...value].some((scalar, index, scalars) => hiddenScalar(hidden, allowNewlines, scalar, index, scalars));
}
/** `value` with its hidden characters removed (the ones `hasHiddenText` flags, judged in the original text). They never
 *  showed, so nothing takes their place. */
export function stripHiddenText(value: string, allowNewlines = false): string {
  if (!CONTEXTUAL.test(value)) return value.replace(allowNewlines ? HIDDEN_MULTILINE_ALL : HIDDEN_LINE_ALL, '');
  const hidden = allowNewlines ? HIDDEN_MULTILINE : HIDDEN_LINE;
  return [...value].filter((scalar, index, scalars) => !hiddenScalar(hidden, allowNewlines, scalar, index, scalars)).join('');
}
export type DesignTokens = {
  name: string; version: number;
  fonts: { display: string; body: string; mono: string };
  colors: { light: Record<string, string>; dark: Record<string, string> };
  typeScale: Record<string, string>; space: Record<string, string>; radius: Record<string, string>;
  shadow: Record<string, string>; extra?: Record<string, string>;
};
export type DesignSystemPayload = {
  hasSystem: boolean; modified?: number; unverified?: boolean; checkoutId?: string;
  tokens: DesignTokens; tokensCss: string; rules: string; sources?: string[]; warning?: string; saved?: boolean;
  hasDesignDoc?: boolean;
  designDoc?: string;
  designDocModified?: number;
  designDocValid?: boolean;
  designDocUnverified?: boolean;
  designDocWarning?: string;
};
/** `sessionId`: the thread that created the board (stamped natively on a placed write); it lists the board under "This thread". */
export type BoardTheme = 'light' | 'dark';
/** `auto`: PandaCode chose the spot (automatic placement), so a repack may move the board once the Studio has measured
 *  it; any move or resize clears it (native `design::canvas`). */
export type BoardPlacement = { x: number; y: number; width?: number; group?: string; theme?: BoardTheme; sessionId?: string; auto?: boolean };
export type CanvasSaveResult = { modified: number; warning?: string | null };
/** `design_canvas_repack`: the new canvas revision, the boards it moved and every placement after the repack. */
export type CanvasRepackResult = { modified: number; moved: string[]; boards: Record<string, BoardPlacement>; warning?: string | null };
export const placementFields = ['x', 'y', 'width', 'group', 'theme'] as const;
export type BoardPlacementPatch = {
  [K in keyof BoardPlacement]?: BoardPlacement[K] | (K extends 'x' | 'y' ? never : null);
} & { defaultX?: number; defaultY?: number; expected?: BoardPlacementPatch };

export const PLACEMENT_CONFLICT = 'Canvas placement conflict: this field changed since the edit.';
/** Fields an `expected` guard may name: the placement fields plus the owning thread, as native `design::canvas` checks. */
const guardedFields = [...placementFields, 'sessionId'] as const;
/** Mirrors the native guard: every named field must equal the stored one, `null` meaning absent;
 * an unknown field or a missing placement never matches. */
export function matchesPlacement(placement: BoardPlacement | undefined, expected: BoardPlacementPatch): boolean {
  return Object.entries(expected).every(([field, value]) => value === undefined
    || (placement !== undefined && guardedFields.some(key => key === field && (placement[key] ?? null) === value)));
}

/** `corrupt`: `canvas.json` could not be read. Placement deltas pause (the host refuses them, so owning threads stay on
 *  record) until a full save, the Studio's Reset layout, replaces it; `modified` is then the unreadable file's revision. */
/** `warning`: a read-only note from the host (an entry it skipped); like `corrupt` it never goes back in a save. */
export type CanvasState = { boards: Record<string, BoardPlacement>; modified?: number; checkoutId?: string; corrupt?: boolean; warning?: string };

/** Assign each placement to the live board the checkout resolves its spelling to (keys with no live board keep their
 *  spelling). Matches native `merge_placement`: an owned (`sessionId`) entry beats an unowned one, and when ownership
 *  ties (both owned or both unowned) an exact key beats a case alias. */
export function canonicalBoardPlacements(boards: CanvasState['boards'], find: (name: string) => string | undefined): CanvasState['boards'] {
  const out: CanvasState['boards'] = {};
  for (const [key, placement] of Object.entries(boards)) {
    const target = find(key) ?? key, exact = target === key;
    if (!Object.prototype.hasOwnProperty.call(out, target)) {
      out[target] = placement;
      continue;
    }
    const owned = Boolean(placement.sessionId), priorOwned = Boolean(out[target].sessionId);
    if ((owned && !priorOwned) || (exact && owned === priorOwned)) out[target] = placement;
  }
  return out;
}
/** A canvas read that failed because `canvas.json` itself is unreadable (native `Invalid canvas.json: …`). */
export const isCorruptCanvasError = (error: unknown): boolean => /^Invalid canvas\.json\b/.test(String((error as { message?: unknown })?.message ?? error));
export type DesignAudit = {
  artboard: string; score: number; tokenAdherence: number; hardcodedColors: string[];
  contrastIssues: { pair: string; ratio: number; theme: string; required: number }[];
  warnings: string[]; nodeCount: number;
};
export type DesignTool = 'select' | 'hand' | 'measure' | 'comment';
/** The Studio's right-rail tabs; History shows only in Full View. */
export type StudioPanelTab = 'system' | 'inspect' | 'comments' | 'history';
/** A comment's stable number: 1 + its index in comments.json (every status, every board), so resolving or reopening one
 *  never renumbers the others; a delete may renumber later ones. 0 when `id` is not in the list. */
export const commentNumber = (comments: readonly Pick<DesignComment, 'id'>[], id: string): number => comments.findIndex(c => c.id === id) + 1;
/** A comment's text as one short line for names and History rows ("Tighten the hero…"); empty for blank text. */
export function commentSnippet(text: string, max = 24): string {
  const line = stripHiddenText(String(text ?? ''), true).replace(/\s+/g, ' ').trim();
  return line.length > max ? `${line.slice(0, max - 1).trimEnd()}…` : line;
}
