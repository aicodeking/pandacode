// Phone replies to a design comment (design.reply) and the width-preset pin hint: what the reply box shows and
// the text it sends. No React Native here, so tests/design.test.ts runs it in node.
import { stripHidden } from '../../store/generative.ts';

export type ReplyDraft = { text: string; error?: string };

export function updateReplyDraft(drafts: ReadonlyMap<string, ReplyDraft>, id: string, draft?: ReplyDraft): Map<string, ReplyDraft> {
  const next = new Map(drafts);
  if (draft?.text) next.set(id, draft);
  else next.delete(id);
  return next;
}

export const hasReplyDraft = (drafts: ReadonlyMap<string, ReplyDraft>) =>
  [...drafts.values()].some(draft => !!draft.text.trim());

/** What the reply box's Cancel does: close at once when nothing is typed, else ask before discarding the draft. */
export const replyCancelAction = (draft: ReplyDraft | undefined): 'close' | 'confirm' =>
  replyText(draft?.text ?? '') ? 'confirm' : 'close';

export const REPLY_DISCARD_MESSAGE = 'Your reply isn’t posted.';

/**
 * A reply as the host keeps it: hidden characters dropped (bidi controls, zero-width marks, tags, controls), with line
 * breaks and tabs kept as content like desktop's `stripHiddenText(text, true)`, then trimmed.
 */
export const replyText = (text: string): string =>
  text.replace(/\r\n?/g, '\n').replace(/[^\n\t]+/g, part => stripHidden(part)).trim();

/** What sits under the selected comment: nothing, the "update your computer" hint, or the reply box. */
export type ReplyMode = 'hidden' | 'update' | 'open';

export interface ReplyGate {
  /** A comment is selected. */
  selected: boolean;
  /** The task is archived (or the host says the target is read-only). */
  archived: boolean;
  /** The host serves design.reply: false from host.hello or after it answered with the update note. */
  served: boolean;
  /** This phone may call design.reply (Control or Full, and the Full access switch where it applies). */
  allowed: boolean;
  /** This phone may resolve comments: on an older host, stands in for the reply's own Control check. */
  canResolve: boolean;
}

/** View phones and archived tasks see nothing; an older host shows the update hint to phones that could reply. */
export function replyMode({ selected, archived, served, allowed, canResolve }: ReplyGate): ReplyMode {
  if (!selected || archived) return 'hidden';
  if (!served) return canResolve ? 'update' : 'hidden';
  return allowed ? 'open' : 'hidden';
}

export const REPLY_UPDATE_HINT = 'Update PandaCode on desktop to reply to comments from mobile.';

/** Hosts that lack a method answer with rpc.ts's `outdated()` note (hostCall), or the raw 'Unknown method.'. */
export const isOutdatedError = (error: unknown): boolean => error instanceof Error
  && (error.message === 'Unknown method.' || /^Update PandaCode on .+ to use this\.$/.test(error.message));

export const WIDTH_PIN_HINT = 'Switch Width to Board to place a pin.';

/** At a width preset pins can't be placed: phones that could pin get the hint and a one-tap switch back. */
export const showWidthPinHint = ({ ownWidth, canComment, archived }: { ownWidth: boolean; canComment: boolean; archived: boolean }) =>
  !ownWidth && canComment && !archived;
