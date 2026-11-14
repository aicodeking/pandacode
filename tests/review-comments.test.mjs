import test from 'node:test';
import assert from 'node:assert/strict';

// Line comments' pure parts (docs/line-comments.md): anchoring and patch reading (review-anchor.ts),
// the store (review-comments.ts) and the prompt (review-prompt.ts, loaded with the Add button).
const { makeAnchor, locateAnchor, reconcileComments, patchRows, patchSideLines, clampToHunk, clampToGutter, selectionSpan } = await import('../src/review-anchor.ts');
const { createReviewStore, draftKey, STORED_PREFIX } = await import('../src/review-comments.ts');
const { reviewPrompt, SUMMARY_REQUEST } = await import('../src/review-prompt.ts');

const FILE = ['import a', 'import b', '', 'function one() {', '  return 1;', '}', '', 'function two() {', '  return 2;', '}'];
const comment = (over = {}) => ({ id: 'c1', file: 'src/a.ts', side: 'new', startLine: 4, endLine: 6, text: 'Rename this', status: 'open', anchor: makeAnchor(FILE, 4, 6), ...over });
const input = (over = {}) => ({ file: 'src/a.ts', side: 'new', startLine: 2, endLine: 2, text: 'Why b?', anchor: makeAnchor(FILE, 2, 2), ...over });
const live = comment => !comment.change;
const all = () => true;
let drafted = 0;
/** Adds a comment as the diff does: a draft committed with its text. */
const add = (store, over = {}, thread = 's1') => {
  const key = draftKey(thread, `draft-${++drafted}`);
  store.setDraft(key, input(over));
  return store.commit(key, thread, input(over).text);
};

/** A store over an in-memory local storage; `composed` collects what Add put in the composer, and for which thread. */
function storedStore({ items = new Map(), now = () => 1_000, keep = () => true, compose = true } = {}) {
  const storage = {
    get length() { return items.size; },
    key: index => [...items.keys()][index] ?? null,
    getItem: key => items.get(key) ?? null,
    setItem: (key, value) => { items.set(key, String(value)); },
    removeItem: key => { items.delete(key); },
  };
  const composed = [], threads = [];
  const store = createReviewStore({ storage, now, keep, compose: (text, thread) => { if (compose) composed.push(text); threads.push(thread); return compose; } });
  return { store, items, composed, threads };
}

test('an anchor keeps the covered lines and up to three known lines of context each side', () => {
  const anchor = makeAnchor(FILE, 4, 6);
  assert.equal(anchor.text, 'function one() {\n  return 1;\n}');
  assert.deepEqual(anchor.before, ['import a', 'import b', '']);
  assert.deepEqual(anchor.after, ['', 'function two() {', '  return 2;']);
  const sparse = [];
  sparse[9] = 'a'; sparse[10] = 'b'; sparse[11] = 'c';
  assert.deepEqual(makeAnchor(sparse, 11, 11), { text: 'b', before: ['a'], after: ['c'] });
});

test('a comment follows its text: lines inserted above move it, and trailing whitespace is ignored', () => {
  const c = comment();
  assert.deepEqual(locateAnchor(FILE, c), { state: 'same', startLine: 4, endLine: 6 });
  assert.equal(locateAnchor(FILE.map(line => `${line}  `), c).state, 'same');
  const edited = ['// header', '// more', ...FILE];
  const { placed, updates } = reconcileComments([c], edited);
  assert.deepEqual(updates, [{ id: 'c1', startLine: 6, endLine: 8 }]);
  assert.deepEqual([placed[0].startLine, placed[0].outdated], [6, false]);
});

test('copies of its text are told apart by context, then by distance; of several, one with none of its context is another place', () => {
  const lines = ['function one() {', '  return x;', '}', '', 'function two() {', '  return x;', '}'];
  const two = comment({ startLine: 6, endLine: 7, anchor: makeAnchor(lines, 6, 7) });
  assert.deepEqual(locateAnchor(['// a', '// b', '// c', ...lines], two), { state: 'moved', startLine: 9, endLine: 10 });
  const bare = comment({ startLine: 5, endLine: 5, anchor: { text: 'x', before: [], after: [] } });
  assert.deepEqual(locateAnchor(['x', 'y', 'y', 'y', 'y', 'y', 'x'], bare), { state: 'moved', startLine: 7, endLine: 7 });
  const one = comment({ startLine: 2, endLine: 2, anchor: makeAnchor(lines, 2, 2) });
  assert.equal(locateAnchor(['  return x;', 'a', 'b', 'c', '  return x;', 'd'], one).state, 'outdated');
});

test('a copy away from its old position needs context agreeing near it: its neighbours may change, an unrelated copy is not it', () => {
  const c = comment({ startLine: 5, endLine: 5, anchor: makeAnchor(FILE, 5, 5) });
  // A log line added above and below it: its nearest neighbours changed, the lines past them did not.
  const logged = [...FILE.slice(0, 4), '  log();', FILE[4], '  log();', ...FILE.slice(5)];
  assert.deepEqual(locateAnchor(logged, c), { state: 'moved', startLine: 6, endLine: 6 });
  // Its own line rewritten, and the only copy of its text 70 lines away among unrelated code (blank lines do not count).
  const far = [...FILE.map(line => line.replace('return 1;', 'return 10;')), ...Array.from({ length: 70 }, (_, k) => `const v${k} = ${k};`), '', '  return 1;', ''];
  assert.equal(locateAnchor(far, c).state, 'outdated');
});

test('a copy away from its old position needs its nearest context line where it was: an identical guard line in the next function is not it', () => {
  const lines = ['function one(x) {', '  if (!x) return;', '  return x;', '}', '', 'function two(x) {', '  if (!x) return;', '  const y = x * 2;', '  log(y);', '  return y;', '}'];
  const guard = comment({ side: 'old', startLine: 2, endLine: 2, anchor: makeAnchor(lines, 2, 2) });
  assert.equal(locateAnchor(lines, guard).state, 'same');
  // Its own guard rewritten: the other function's copy agrees only on a `}` three lines off.
  const rewritten = lines.map((line, k) => k === 1 ? '  if (x == null) return;' : line);
  assert.deepEqual(locateAnchor(rewritten, guard), { state: 'outdated', startLine: 2, endLine: 2 });
});

test('a comment whose lines changed or are not shown is Outdated, and opens again when they return', () => {
  const c = comment();
  const rewritten = FILE.map(line => line.replace('return 1;', 'return 42;'));
  const { placed, updates } = reconcileComments([c], rewritten);
  assert.deepEqual(updates, [{ id: 'c1', status: 'outdated' }]);
  assert.deepEqual([placed[0].outdated, placed[0].startLine], [true, 4]);
  assert.deepEqual(reconcileComments([{ ...c, status: 'outdated' }], FILE).updates, [{ id: 'c1', status: 'open' }]);
  const sparse = [];
  sparse[19] = 'other';
  const away = reconcileComments([c], sparse);
  assert.deepEqual(away.updates, [{ id: 'c1', status: 'outdated' }]);
  assert.deepEqual([away.placed[0].outdated, away.placed[0].startLine, away.placed[0].endLine], [true, 4, 6]);
});

const PATCH = 'diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,3 +1,4 @@\n a\n-b\n+B\n+C\n c\n@@ -20,2 +21,2 @@\n y\n-z\n+Z\n';

test('a patch is read per side and per hunk; the final newline is not a blank line', () => {
  const { rows, hunks } = patchRows(PATCH);
  const { old, new: next } = patchSideLines(rows);
  assert.deepEqual([old[0], old[1], old[2], next[1], next[2], next[3]], ['a', 'b', 'c', 'B', 'C', 'c']);
  assert.equal(next[23], undefined);
  assert.equal(rows.length, 8);
  assert.deepEqual(hunks, [{ oldStart: 1, oldCount: 3, newStart: 1, newCount: 4 }, { oldStart: 20, oldCount: 2, newStart: 21, newCount: 2 }]);
});

test('a selection stays in its hunk, and a range across deleted and added lines covers the new-side lines', () => {
  const { rows, hunks } = patchRows(PATCH);
  assert.deepEqual(clampToHunk(hunks, { start: 2, side: 'additions', end: 22, endSide: 'additions' }), { start: 2, side: 'additions', end: 4, endSide: 'additions' });
  assert.deepEqual(selectionSpan(rows, { start: 3, side: 'additions', end: 2, endSide: 'additions' }), { side: 'new', startLine: 2, endLine: 3 });
  assert.deepEqual(selectionSpan(rows, { start: 2, side: 'deletions', end: 3, endSide: 'additions' }), { side: 'new', startLine: 2, endLine: 3 });
  assert.deepEqual(selectionSpan(rows, { start: 2, side: 'deletions', end: 2, endSide: 'deletions' }), { side: 'old', startLine: 2, endLine: 2 });
  // Between two deleted lines across a context line: the new-side lines it covers, not "deleted lines".
  const across = patchRows('@@ -1,3 +1,1 @@\n-p\n q\n-r\n').rows;
  assert.deepEqual(selectionSpan(across, { start: 1, side: 'deletions', end: 3, endSide: 'deletions' }), { side: 'new', startLine: 1, endLine: 1 });
  assert.deepEqual(selectionSpan(patchRows('@@ -1,2 +0,0 @@\n-p\n-r\n').rows, { start: 2, side: 'deletions', end: 1, endSide: 'deletions' }), { side: 'old', startLine: 1, endLine: 2 });
  // Ends that are no rows of the patch (a split diff's left-column context line) are no selection.
  assert.equal(selectionSpan(rows, { start: 1, side: 'deletions', end: 3, endSide: 'additions' }), null);
});

test('a keyboard range from a deleted line ends on the context line at its hunk\'s edge, by its new-side number', () => {
  const patch = patchRows(PATCH);
  // Deleted b (old 2) to the next hunk: the hunk ends on context c, old 3, numbered 4 in the unified gutter.
  assert.deepEqual(clampToGutter(patch, { start: 2, side: 'deletions', end: 22, endSide: 'additions' }), { start: 2, side: 'deletions', end: 4, endSide: 'additions' });
  // Deleted z (old 21) back to the first hunk: the hunk starts on context y, old 20, numbered 21.
  assert.deepEqual(clampToGutter(patch, { start: 21, side: 'deletions', end: 1, endSide: 'additions' }), { start: 21, side: 'deletions', end: 21, endSide: 'additions' });
  // Within its hunk, or kept on the new side, a range is clampToHunk's.
  assert.deepEqual(clampToGutter(patch, { start: 2, side: 'deletions', end: 3, endSide: 'additions' }), { start: 2, side: 'deletions', end: 3, endSide: 'additions' });
  assert.deepEqual(clampToGutter(patch, { start: 2, side: 'additions', end: 22, endSide: 'additions' }), clampToHunk(patch.hunks, { start: 2, side: 'additions', end: 22, endSide: 'additions' }));
});

test('the prompt lists file, lines and text, quoting the code of every comment', () => {
  const prompt = reviewPrompt([
    comment({ startLine: 4, endLine: 6, text: 'Rename this' }),
    comment({ side: 'old', startLine: 13, endLine: 13, text: 'Why drop it?', anchor: { text: '    legacy();', before: [], after: [] } }),
    comment({ status: 'outdated', startLine: 2, endLine: 2, text: 'Old', anchor: { text: 'const total = 1;', before: [], after: [] } }),
    comment({ change: 't1', turn: 'Nov 28, 14:32', startLine: 7, endLine: 7, text: 'Snap', anchor: { text: 'return x;', before: [], after: [] } }),
    comment({ change: 'compare:main', note: 'compared with main', side: 'old', status: 'outdated', startLine: 3, endLine: 3, text: 'Base', anchor: { text: 'a();', before: [], after: [] } }),
    comment({ change: 'commit:abc', note: 'in commit abc1234', startLine: 5, endLine: 5, text: 'One', anchor: { text: 'b();', before: [], after: [] } }),
  ]);
  assert.equal(prompt, [
    '1. src/a.ts, lines 4–6\n   Rename this\n   Written on:\n      function one() {\n        return 1;\n      }',
    '2. src/a.ts, line 13 (deleted lines)\n   Why drop it?\n   Written on:\n      legacy();',
    '3. src/a.ts, line 2 (no longer in the diff as written)\n   Old\n   Written on:\n      const total = 1;',
    '4. src/a.ts, line 7 (in the saved diff of the turn from Nov 28, 14:32)\n   Snap\n   Written on:\n      return x;',
    '5. src/a.ts, line 3 (compared with main; deleted lines; no longer in the diff as written)\n   Base\n   Written on:\n      a();',
    '6. src/a.ts, line 5 (in commit abc1234)\n   One\n   Written on:\n      b();',
    SUMMARY_REQUEST,
  ].join('\n\n'));
  assert.equal(reviewPrompt([]), '');
});

test('comments are kept per thread, edited and deleted', () => {
  const { store } = storedStore();
  const key = draftKey('', 'src/a.ts');
  store.setDraft(key, input());
  assert.equal(store.commit(key, '', 'Why b?'), null, 'no thread, no comment');
  const first = add(store);
  add(store, { file: 'src/b.ts' });
  assert.deepEqual(store.forFile('src/a.ts', undefined, 's1').map(c => c.id), [first.id]);
  assert.equal(store.forFile('src/a.ts', 'turn-1', 's1').length, 0, "a saved diff's comments are its own");
  store.update({ id: first.id, text: '  Edited  ' }, 's1');
  assert.equal(store.forFile('src/a.ts', undefined, 's1')[0].text, 'Edited');
  assert.equal(store.forFile('src/a.ts', undefined, 's2').length, 0);
  store.remove(first.id, 's1');
  assert.equal(store.count(all, 's1'), 1);
  const field = draftKey('s1', 'src/d.ts');
  store.setDraft(field, input({ file: 'src/d.ts', text: '' }));
  assert.equal(store.count(all, 's1'), 1, 'an empty new comment is not counted');
  store.setText(field, 'Typed, not left');
  assert.equal(store.count(all, 's1'), 2, 'one holding text is, as Add would add it');
  store.discard(field, 's1');
  const left = store.forFile('src/b.ts', undefined, 's1')[0].id, typed = draftKey('s1', 'src/c.ts');
  store.setText(left, 'Typed');
  store.setDraft(typed, input({ file: 'src/c.ts' }));
  store.forget(['s1']);
  assert.equal(store.count(all, 's1'), 0, 'a deleted thread takes its comments');
  assert.deepEqual([store.text(left), store.draft(typed)], [undefined, undefined], 'and the text in their fields');
  assert.equal(add(store), null, 'and takes none afterwards');
});

test("a saved diff's Send leaves the live comments; with no composer nothing is cleared", () => {
  const { store, composed, threads } = storedStore();
  add(store, { text: 'Live' });
  add(store, { text: 'Snapshot', change: 't1' });
  assert.equal(store.send(c => c.change === 't1', 's1', reviewPrompt), 1);
  assert.match(composed[0], /Snapshot/);
  assert.deepEqual(threads, ['s1'], "only the comments' own thread's composer may take them");
  assert.deepEqual([store.count(all, 's1'), store.count(live, 's1')], [1, 1]);
  const none = storedStore({ compose: false });
  add(none.store);
  assert.equal(none.store.send(live, 's1', reviewPrompt), 0);
  assert.equal(none.store.count(all, 's1'), 1);
});

test('storage: expired entries go, Keep unsent drafts off writes nothing', () => {
  const items = new Map([[`${STORED_PREFIX}old`, JSON.stringify({ t: 1, comments: [comment()] })]]);
  const day = 24 * 60 * 60 * 1000;
  const later = storedStore({ items, now: () => 40 * day });
  later.store.expire();
  assert.equal(items.size, 0, 'older than 30 days: gone');
  const corrupt = [comment({ id: 'a', startLine: 0 }), comment({ id: 'b', startLine: 6, endLine: 4 }), comment({ id: 'c', endLine: 1e9 + 0.5 }), comment({ id: 'd', side: 'both' }), comment({ id: 'e' })];
  const read = storedStore({ items: new Map([[`${STORED_PREFIX}s1`, JSON.stringify({ t: 1_000, comments: corrupt })]]) });
  assert.deepEqual(read.store.forFile('src/a.ts', undefined, 's1').map(c => c.id), ['e'], 'entries with unusable lines or side are skipped');
  const off = storedStore({ keep: () => false });
  add(off.store);
  assert.equal(off.items.size, 0);
  assert.equal(off.store.count(all, 's1'), 1, 'kept for this launch');
});

test('a discarded draft or cancelled edit does not come back after a restart', () => {
  const { store, items } = storedStore();
  const saved = add(store);
  const key = draftKey('s1', 'src/b.ts');
  store.setDraft(key, { ...input({ file: 'src/b.ts' }), text: 'Half typed' });
  store.setText(saved.id, 'Edited, then cancelled');
  store.flush();
  assert.match(items.get(`${STORED_PREFIX}s1`), /Half typed/);
  store.discard(key, 's1');
  store.discard(saved.id, 's1');
  const stored = items.get(`${STORED_PREFIX}s1`);
  assert.doesNotMatch(stored, /Half typed|cancelled/);
  assert.match(stored, /Why b\?/);
});

test('Clear saved drafts holds: only the thread on screen keeps its comments, unstored', () => {
  const { store, items } = storedStore();
  const other = add(store, { text: 'Elsewhere' }, 's2');
  store.setText(other.id, 'Being edited');
  store.setDraft(draftKey('s2', 'src/c.ts'), input({ file: 'src/c.ts', text: 'Typed' }));
  add(store, { text: 'On screen' });
  store.clearStored(id => id === 's1');
  assert.equal(items.size, 0);
  assert.deepEqual([store.count(all, 's1'), store.count(all, 's2'), store.text(other.id)], [1, 0, undefined]);
});
