// Reload rules for hub screens that show a list and an open item at once (Rooms): pure, so they are
// tested without rendering.

/** A loader's reload (`useLoad`), or none while that part of the screen is not shown. */
export type Reload = (() => Promise<unknown>) | null | undefined;

/** Pull-to-refresh: every shown part reloads together (a room list and the open room's timeline). */
export async function refreshAll(reloads: readonly Reload[]): Promise<void> {
  await Promise.all(reloads.map(reload => reload?.()));
}

/** Posts, then reloads what shows the post, so it appears without a manual refresh. A failed post
 * throws before the reload, for the caller to show. */
export async function postThenReload(post: () => Promise<unknown>, reload: Reload): Promise<void> {
  await post();
  await reload?.();
}
