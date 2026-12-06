// The Studio reads native design refusals by their English text (src/design-errors.ts). This reads each message from
// the Rust source at test time, so a reworded message fails here instead of silently breaking conflict handling.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import {
  isArtboardConflict, isBoardGone, isCanvasChanged, isCanvasStale, isChangedSince, isCheckoutChanged, isCheckoutMissing,
  isNoArtboard, isPinStale, isWriteConflict,
} from '../src/design-errors.ts';

const rust = file => readFile(new URL(`../src-tauri/src/${file}`, import.meta.url), 'utf8');
/** A Rust string literal's text from just after its opening quote: line continuations joined, `{name}` filled in. */
function literalAt(source, start) {
  let end = start;
  while (end < source.length && !(source[end] === '"' && source[end - 1] !== '\\')) end++;
  return source.slice(start, end).replace(/\\\r?\n\s*/g, '').replace(/\\"/g, '"').replace(/\{[^}]*\}/g, 'pricing.html');
}
/** The value of `const NAME: &str = "…";` in `file`. */
async function rustConst(file, name) {
  const source = await rust(file);
  const at = source.match(new RegExp(`const ${name}: &str =\\s*"`));
  assert.ok(at, `${file}: const ${name}: &str not found. If it moved or was renamed, update tests/design-error-contract.test.mjs and src/design-errors.ts.`);
  return literalAt(source, at.index + at[0].length);
}
/** Every string literal in `file` that starts with `prefix`. */
async function rustMessages(file, prefix) {
  const source = await rust(file), found = [];
  for (let at = source.indexOf(`"${prefix}`); at >= 0; at = source.indexOf(`"${prefix}`, at + 1)) found.push(literalAt(source, at + 1));
  assert.ok(found.length, `${file}: no message starting "${prefix}" found. If it was reworded, update tests/design-error-contract.test.mjs and src/design-errors.ts.`);
  return found;
}
const expectAll = (predicate, messages, expected = true) => {
  for (const message of messages) assert.equal(predicate(message), expected, `${predicate.name}(${JSON.stringify(message)}) should be ${expected}`);
};

test('checkout predicates match the native checkout messages', async () => {
  const changed = [await rustConst('checkout/mod.rs', 'CHECKOUT_CHANGED'), ...await rustMessages('design/ipc.rs', 'Checkout changed since')];
  expectAll(isCheckoutChanged, changed);
  expectAll(isCanvasStale, changed);
  const missing = [
    ...await rustMessages('checkout/mod.rs', 'Checkout is unavailable'),
    ...await rustMessages('checkout/stored.rs', 'Worktree checkout is unavailable'),
    ...await rustMessages('checkout/stored.rs', 'Project folder is unavailable'),
    ...await rustMessages('storage/sessions.rs', 'Worktree folder is unavailable'),
  ];
  expectAll(isCheckoutMissing, missing);
  expectAll(isCheckoutMissing, changed, false);
});

test('canvas predicates match the native canvas snapshot guard', async () => {
  const messages = await rustMessages('design/comments/revision.rs', 'Canvas changed since you last read');
  expectAll(isCanvasChanged, messages);
  expectAll(isCanvasStale, messages);
});

test('missing-board predicates match "No artboard named"', async () => {
  const missing = await rustMessages('design/artboards.rs', 'No artboard named');
  expectAll(isNoArtboard, missing);
  expectAll(isBoardGone, missing);
  expectAll(isBoardGone, await rustMessages('design/rename.rs', 'There are no artboards yet'));
});

test('board conflict predicates match the native write, rename and delete guards', async () => {
  const conflicts = [
    await rustConst('design/rename.rs', 'RENAME_CHANGED'),
    await rustConst('design/canvas/delete.rs', 'CHANGED'),
    ...await rustMessages('design/artboards.rs', 'Artboard conflict:'),
  ];
  expectAll(isArtboardConflict, conflicts);
  const renameChanged = await rustConst('design/rename.rs', 'RENAME_CHANGED');
  assert.ok(isChangedSince(renameChanged), 'a stale rename reloads and asks to try again');
  assert.ok(isWriteConflict(renameChanged));
});

test('a rename refusal is shown as is, never treated as a stale revision', async () => {
  const refusals = [
    ...await rustMessages('design/rename.rs', 'The artboard is already named'),
    ...await rustMessages('design/rename.rs', 'Artboard names that differ only in letter case'),
    ...await rustMessages('design/rename.rs', 'Artboard conflict: an artboard named'),
  ];
  expectAll(isChangedSince, refusals, false);
  expectAll(isNoArtboard, refusals, false);
});

test('comment pin predicates match every stale-pin message', async () => {
  const stale = await Promise.all([
    rustConst('design/comments/mutate.rs', 'BOARD_CHANGED'),
    rustConst('design/comments/mutate.rs', 'CANVAS_CHANGED'),
    rustConst('design/comments/mutate.rs', 'SYSTEM_CHANGED'),
    rustConst('design/artboards.rs', 'CHANGED'),
  ]);
  expectAll(isPinStale, stale);
  // A refusal the user must fix (hidden characters) is reported, not reloaded.
  expectAll(isPinStale, [await rustConst('design/comments.rs', 'COMMENT_HIDDEN')], false);
});

test('DESIGN.md conflict constants match isWriteConflict while non-conflict refusals do not', async () => {
  const conflicts = await Promise.all([
    rustConst('design/design_doc.rs', 'DESIGN_DOC_CONFLICT'),
    rustConst('design/design_doc.rs', 'DESIGN_DOC_PUBLICATION_CONFLICT'),
    rustConst('design/design_doc.rs', 'DESIGN_DOC_UNVERIFIED_CONFLICT'),
  ]);
  expectAll(isWriteConflict, conflicts, true);
  const nonConflicts = await Promise.all([
    rustConst('design/design_doc.rs', 'DESIGN_DOC_HIDDEN'),
    rustConst('design/design_doc.rs', 'DESIGN_DOC_TOO_LARGE_OR_NUL'),
    rustConst('design/design_doc.rs', 'DESIGN_DOC_NON_UTF8'),
    rustConst('design/design_doc.rs', 'DESIGN_DOC_UNREADABLE'),
  ]);
  expectAll(isWriteConflict, nonConflicts, false);
});

test('the contract reader fails clearly when a constant is missing', async () => {
  await assert.rejects(rustConst('checkout/mod.rs', 'NO_SUCH_CONSTANT'), /const NO_SUCH_CONSTANT: &str not found/);
});
