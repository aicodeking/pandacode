import test from 'node:test';
import assert from 'node:assert/strict';
// dom.ts's fileIcon reads the theme once its lazy icon chunk has loaded.
globalThis.document ??= { documentElement: { dataset: {} } };
import { DELIVERABLE_MAX, DELIVERABLE_MIN_ADDITIONS, deliverableFiles, deliverablesStrip, isDeliverablePath } from '../src/deliverables.ts';

const file = (path, status, additions, extra = {}) => ({ path, status, additions, deletions: 0, ...extra });
const changes = (files, extra = {}) => ({ id: 'turn', files, additions: 0, deletions: 0, truncated: false, concurrent: false, attributed: true, ...extra });

test('only added files are deliverables; modified, deleted and renamed are edits', () => {
  const result = deliverableFiles(changes([
    file('docs/new.md', 'added', 50),
    file('README.md', 'modified', 500),
    file('old.md', 'deleted', 500),
    file('moved.md', 'renamed', 500, { oldPath: 'was.md' }),
  ]));
  assert.deepEqual(result.map(entry => entry.path), ['docs/new.md']);
});

test('the deliverable extension set is exactly .md and .mdx, in any case', () => {
  const paths = ['guide.md', 'GUIDE.MD', 'Guide.Md', 'notes.mdx', 'NOTES.MDX', 'manual.markdown', 'story.txt', 'code.rs', 'doc.mdwn', 'noext', '.md', 'folder.md/inner.ts'];
  const accepted = paths.filter(isDeliverablePath);
  assert.deepEqual(accepted, ['guide.md', 'GUIDE.MD', 'Guide.Md', 'notes.mdx', 'NOTES.MDX']);
  // D3 is new .md/.mdx only: .markdown is excluded deliberately even though it is prose.
  assert.equal(isDeliverablePath('manual.markdown'), false);
});

test('documents under DELIVERABLE_MIN_ADDITIONS additions are not deliverables', () => {
  assert.equal(DELIVERABLE_MIN_ADDITIONS, 30);
  const result = deliverableFiles(changes([
    file('short.md', 'added', 29),
    file('exact.md', 'added', 30),
    file('unknown.md', 'added', null),
  ]));
  assert.deepEqual(result.map(entry => entry.path), ['exact.md']);
});

test('binary files are never deliverables however large', () => {
  const result = deliverableFiles(changes([
    file('doc.md', 'added', 500, { binary: true }),
    file('real.md', 'added', 40),
  ]));
  assert.deepEqual(result.map(entry => entry.path), ['real.md']);
});

test('unattributed, empty, missing and null change sets yield nothing', () => {
  assert.deepEqual(deliverableFiles(undefined), []);
  assert.deepEqual(deliverableFiles(null), []);
  assert.deepEqual(deliverableFiles(changes([file('docs/a.md', 'added', 100)], { attributed: false })), []);
  assert.deepEqual(deliverableFiles(changes([])), []);
});

test('nothing inside .pandacode counts, at any depth', () => {
  const result = deliverableFiles(changes([
    file('.pandacode/notes.md', 'added', 100),
    file('src/.pandacode/cache/inner.md', 'added', 100),
    file('docs/real.md', 'added', 100),
  ]));
  assert.deepEqual(result.map(entry => entry.path), ['docs/real.md']);
  assert.equal(isDeliverablePath('.pandacode/a.md'), false);
  assert.equal(isDeliverablePath('a/.pandacode/b.md'), false);
});

test('at most DELIVERABLE_MAX are kept, ranked shallow first, then additions, then path', () => {
  assert.equal(DELIVERABLE_MAX, 3);
  const result = deliverableFiles(changes([
    file('a/very/deep/nested/path/notes.md', 'added', 99),
    file('deep/one/two/three.md', 'added', 99),
    file('docs/guide.md', 'added', 31),
    file('README.md', 'added', 31),
    file('docs/aaa.md', 'added', 31),
  ]));
  // Depth ascending, then additions descending, then path ascending; the cap keeps three.
  assert.deepEqual(result.map(entry => entry.path), ['README.md', 'docs/aaa.md', 'docs/guide.md']);
  assert.deepEqual(result.map(entry => entry.additions), [31, 31, 31]);
  assert.equal(result.length, DELIVERABLE_MAX);
});

test('the most substantial document leads among equally shallow paths', () => {
  const result = deliverableFiles(changes([
    file('docs/small.md', 'added', 30),
    file('docs/big.md', 'added', 400),
    file('root.md', 'added', 35),
  ]));
  assert.deepEqual(result.map(entry => [entry.path, entry.additions]), [['root.md', 35], ['docs/big.md', 400], ['docs/small.md', 30]]);
});

test('docs/ ranks before a deep path even when the deep path is larger', () => {
  const result = deliverableFiles(changes([
    file('src/a/b/c/d/deep.md', 'added', 900),
    file('docs/api.md', 'added', 30),
  ]));
  // Both qualify; the shallow docs/ path leads despite the deep path's larger additions.
  assert.deepEqual(result.map(entry => entry.path), ['docs/api.md', 'src/a/b/c/d/deep.md']);
});

test('a tie on depth and additions resolves by path ascending, repeatably', () => {
  const files = [file('beta.md', 'added', 50), file('alpha.md', 'added', 50), file('zeta.md', 'added', 50), file('gamma.md', 'added', 50)];
  const first = deliverableFiles(changes(files));
  const second = deliverableFiles(changes(structuredClone(files)));
  assert.deepEqual(first.map(entry => entry.path), ['alpha.md', 'beta.md', 'gamma.md'], 'the cap keeps the first three by path order');
  assert.deepEqual(first, second);
});

test('combined cards are read from their merged files without re-merging runs', () => {
  const combined = { ...changes([file('docs/merged.md', 'added', 60)]), runs: [{ id: 'a' }, { id: 'b' }] };
  const result = deliverableFiles(combined);
  assert.deepEqual(result.map(entry => [entry.path, entry.additions]), [['docs/merged.md', 60]]);
});

/* The O2 strip draws deliverableFiles() beside a card's changes foot (deliverablesStrip above). */

test('the strip lists one row per deliverable with Read, Diff and one dismiss', () => {
  const html = deliverablesStrip('task', changes([file('docs/plan.md', 'added', 40), file('src/app.ts', 'modified', 9)]));
  assert.match(html, /section class="turn-deliverables" aria-label="Documents created this turn" data-session-id="task" data-changes-id="turn"/);
  assert.equal(html.split('class="turn-deliverable"').length - 1, 1, 'only the deliverable gets a row');
  assert.match(html, /data-action="open-file" data-path="docs\/plan\.md" title="Read docs\/plan\.md" aria-label="Read docs\/plan\.md"/);
  assert.match(html, /data-action="open-turn-diff" data-path="docs\/plan\.md"/);
  assert.match(html, /class="change-counts"><span class="change-additions">\+40</);
  assert.match(html, /title="docs\/plan\.md">plan\.md</, 'the row shows the file name and carries the full path');
  assert.match(html, /data-action="dismiss-deliverables" title="Dismiss documents from this turn" aria-label="Dismiss documents from this turn"/);
  assert.doesNotMatch(html, /data-path="src\/app\.ts"|aria-label="Read src\/app\.ts"/, 'a modified file is not a deliverable row');
});

test('a dismissed, unattributed or deliverable-free change set renders no strip', () => {
  const files = [file('docs/plan.md', 'added', 40)];
  assert.equal(deliverablesStrip('task', changes(files), true), '');
  assert.equal(deliverablesStrip('task', changes(files, { attributed: false })), '');
  assert.equal(deliverablesStrip('task', changes([file('docs/plan.md', 'modified', 40)])), '');
  assert.equal(deliverablesStrip('task', changes([file('docs/notes.md', 'added', 3)])), '');
});

test('the strip keeps the classifier cap and escapes hostile paths', () => {
  const files = ['a.md', 'b.md', 'c.md', 'd.md', 'e.md'].map(name => file(name, 'added', 50));
  const html = deliverablesStrip('task', changes(files));
  assert.equal(html.split('class="turn-deliverable"').length - 1, DELIVERABLE_MAX, 'the strip shows no more than the classifier capped');
  const hostile = 'docs/"><script>alert(1)</script>plan.md';
  const escaped = deliverablesStrip('task', changes([file(hostile, 'added', 60)]));
  assert.doesNotMatch(escaped, /<script>|">plan/);
  assert.match(escaped, /&lt;script&gt;/);
  assert.match(escaped, /&quot;&gt;&lt;script/);
});
