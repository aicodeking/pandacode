/** How the Studio reads the native design commands' refusals. Rust returns plain English strings
 *  (`src-tauri/src/design/*.rs`, `storage.rs`), so every matcher on them lives here, and
 *  `tests/design-error-contract.test.mjs` reads the Rust messages from source and checks each predicate against them. */

/** The checkout's folder is gone (a deleted worktree, a moved project): root.rs, checkout.rs, storage.rs. */
export const isCheckoutMissing = (message: string): boolean =>
  /^(?:Worktree (?:folder|checkout)|Project folder|Checkout) is unavailable\b/i.test(message);

/** Another view switched or rewrote the checkout: checkout.rs `CHECKOUT_CHANGED`, ipc.rs's expected-checkout guard. */
export const isCheckoutChanged = (message: string): boolean => /\b(?:Design checkout|Checkout) changed\b/i.test(message);

/** canvas.json changed under a guarded write: comments.rs's snapshot guard (`Canvas changed since …`, `Canvas conflict: …`). */
export const isCanvasChanged = (message: string): boolean => /\bCanvas (?:changed|conflict:)/i.test(message);

/** The canvas or checkout a layout write targeted moved on: a fresh read re-checks it. */
export const isCanvasStale = (message: string): boolean => isCanvasChanged(message) || isCheckoutChanged(message);

/** An exact read named a board that is gone: artboards.rs `No artboard named …`. */
export const isNoArtboard = (message: string): boolean => /^No artboard named /i.test(message);

/** A board card's source went away (renamed or deleted): its note says so rather than quoting the error. */
export const isBoardGone = (message: string): boolean => /no artboard|no longer exists|not found|does not exist/i.test(message);

/** A board write, rename or delete raced another writer: artboards.rs and rename.rs `Artboard conflict: …`, canvas.rs's
 *  delete guard `Artboard changed since …`. */
export const isArtboardConflict = (message: string): boolean => /\bArtboard\b.*(?:conflict|changed)/i.test(message);

/** A revision-guarded write saw a newer file (`… changed since …`): rename.rs `RENAME_CHANGED`. Never a rename refusal
 *  (a taken name, a case clash), which the user fixes by choosing another name. */
export const isChangedSince = (message: string): boolean => /\bchanged since\b/i.test(message);

/** A design-system save lost a race (`… changed since …` or `… conflict: …`): the edits stay and the status says so. */
export const isWriteConflict = (message: string): boolean => /changed since|conflict/i.test(message);

/** A comment pin placed on a board, canvas, system or checkout that changed since: comments.rs `BOARD_CHANGED`,
 *  `CANVAS_CHANGED`, `SYSTEM_CHANGED`, artboards.rs `CHANGED` (the preview's revision). */
export const isPinStale = (message: string): boolean =>
  /artboard.*(?:changed|conflict|no longer exists)|(?:canvas|design (?:system|tokens)|checkout).*(?:changed|conflict)/i.test(message);
