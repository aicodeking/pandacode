// The loaded comment window across a write (a reply, a resolve or a reopen). Continuations are rebuilt in the new
// revision's ordering; fetched earlier replies belong only to their verified comments revision. No React Native here.
import type { DesignComment, DesignComments, listComments } from '../../connect/api/design.ts';

/** Rebuild the loaded prefix using only cursors from the refreshed revision: resolving can move an old cursor. */
export async function rebuildCommentWindow(
  loadedCount: number, loadPage: (options?: Parameters<typeof listComments>[3]) => Promise<DesignComments>,
): Promise<DesignComments> {
  let page = await loadPage();
  const revision = page.commentsModified;
  const comments = [...page.comments];
  while (comments.length < loadedCount && page.hasMore && page.nextAfterIndex != null) {
    page = await loadPage({ afterIndex: page.nextAfterIndex, expectedCommentsModified: revision });
    comments.push(...page.comments);
  }
  return { ...page, comments, truncated: page.truncated || comments.some(c => c.repliesTruncated === true) };
}

/** Keep an off-page thread only after reading it at this listing's revision; a complete list proves absence. */
export async function verifiedCommentWindow(
  page: DesignComments, commentId: string, loadThread: (revision: number) => Promise<DesignComment | undefined>,
): Promise<DesignComments> {
  if (page.comments.some(c => c.id === commentId) || page.hasMore !== true || page.commentsModified === undefined) return page;
  const verified = await loadThread(page.commentsModified);
  return verified?.id === commentId ? { ...page, comments: [...page.comments, verified] } : page;
}

/**
 * `pages` with the host's copy of `written` in place of the comment's loaded copy. The host answers a write with the
 * comment it saved, its replies a bounded slice (`replyOffset`, `repliesTruncated`, `nextBeforeReply`), but without
 * the listing's `index`, so the loaded one stays for the pin's number. A page without the comment is returned as is.
 */
export function withWritten(pages: readonly DesignComment[], written: DesignComment): DesignComment[] {
  const loaded = pages.find(c => c.id === written.id);
  if (!loaded) return [...pages];
  const index = written.index ?? loaded.index;
  return pages.map(c => c.id !== written.id ? c : { ...written, ...(index !== undefined ? { index } : {}) });
}

/**
 * Discard every cached slice when its revision changes or cannot be verified. On the same revision, an entry stays
 * only when its replies end exactly where `written`'s slice begins (the host appended, as expected); it is dropped
 * when the slice starts elsewhere or carries the whole thread, so the row offers to load the missing replies again
 * instead of showing a gap or a reply twice.
 */
export function threadsAfterWrite(
  threads: ReadonlyMap<string, DesignComment>, written: DesignComment,
  before: Pick<DesignComments, 'checkout' | 'commentsModified'>,
  after: Pick<DesignComments, 'checkout' | 'commentsModified'>,
): Map<string, DesignComment> {
  if (!before.checkout || before.checkout !== after.checkout || before.commentsModified === undefined
    || before.commentsModified !== after.commentsModified) return new Map();
  const next = new Map(threads);
  const earlier = next.get(written.id);
  const end = earlier?.replyOffset === undefined ? undefined : earlier.replyOffset + (earlier.replies?.length ?? 0);
  if (earlier && (written.replyOffset === undefined || end !== written.replyOffset)) next.delete(written.id);
  return next;
}
