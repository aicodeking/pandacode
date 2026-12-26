import assert from 'node:assert/strict';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { DiffHunksRenderer, parsePatchFiles, preloadHighlighter } from '@pierre/diffs';
import { wordsWithSpaceDiff } from 'diff';
import { diffRows, mountDiffRows, rowsLanguage, wordSpans } from '../src/changes-rows.ts';

// The Changes panel's light rows must say what the diff engine's rows say: same order, numbers, text and changed words.

const file = (name, body, head = '') => `diff --git a/${name} b/${name}\n${head}--- a/${name}\n+++ b/${name}\n${body}`;
const many = (sign, n) => Array.from({ length: n }, (_, i) => `${sign}const value${i} = ${i};\n`).join('');
const PATCHES = {
  'two hunks': file('a.ts', '@@ -1,3 +1,3 @@ function x()\n const keep = 1;\n-const a = foo(1);\n+const a = bar(1);\n \ttab\n@@ -40,2 +40,3 @@ class Y {\n two\n-b\n+c\n+d\n'),
  'first hunk below line one': file('a.ts', '@@ -9,2 +9,2 @@\n keep\n-old\n+new\n'),
  'rename with edits': file('new.ts', '@@ -1,2 +1,2 @@\n keep\n-old name\n+new name\n', 'similarity index 80%\nrename from old.ts\nrename to new.ts\n'),
  'no newline on both sides': file('a.ts', '@@ -1,2 +1,2 @@\n two\n-b\n\\ No newline at end of file\n+c\n\\ No newline at end of file\n'),
  'no newline on the old side': file('a.ts', '@@ -1 +1 @@\n-b\n\\ No newline at end of file\n+b\n'),
  'no newline after context': file('a.ts', '@@ -1,2 +1,2 @@\n-a\n+b\n last\n\\ No newline at end of file\n'),
  'new file': 'diff --git a/n.ts b/n.ts\nnew file mode 100644\nindex 0000000..1111111\n--- /dev/null\n+++ b/n.ts\n@@ -0,0 +1,2 @@\n+one\n+\n',
  'deleted file': 'diff --git a/n.ts b/n.ts\ndeleted file mode 100644\nindex 1111111..0000000\n--- a/n.ts\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-one\n-two\n',
  'long lines': file('a.ts', `@@ -1,2 +1,2 @@\n-${'x '.repeat(450)}old\n-${'y '.repeat(700)}old\n+${'x '.repeat(450)}new\n+${'y '.repeat(700)}new\n`),
  'tabs and CRLF': file('a.ts', '@@ -1,2 +1,2 @@\n \t\tkeep\tme\r\n-\told\tvalue\r\n+\tnew\tvalue\r\n'),
  'right-to-left text': file('a.ts', '@@ -1,2 +1,2 @@\n const s = "שלום עולם";\n-const t = "مرحبا بالعالم";\n+const t = "مرحبا يا عالم";\n'),
  'realigned block': file('a.ts', '@@ -1,2 +1,4 @@\n-const total = sum(items);\n-return total;\n+// First, a comment.\n+// Then another.\n+const total = sum(values);\n+return total + 1;\n'),
  'blank line slides up': file('a.ts', '@@ -1,4 +1,5 @@\n one\n \n \n+\n two\n'),
  'text that looks like headers': file('a.ts', '@@ -1,2 +1,2 @@\n--- a/not-a-header\n+++ b/not-a-header\n @@ not a hunk\n'),
  'pure insertion': file('a.ts', `@@ -5,1 +5,41 @@\n keep\n${many('+', 40)}`),
};

const OPTIONS = { theme: { dark: 'pierre-dark', light: 'pierre-light' }, themeType: 'dark', preferredHighlighter: 'shiki-js', diffStyle: 'unified', overflow: 'scroll', diffIndicators: 'classic', hunkSeparators: 'metadata', lineDiffType: 'word-alt', maxLineDiffLength: 1_000, tokenizeMaxLineLength: 2_000 };
const textOf = node => node.type === 'text' ? node.value : (node.children ?? []).map(textOf).join('');
/** Column ranges of the engine's changed-word spans. */
function engineSpans(row) {
  const spans = [];
  let at = 0;
  const visit = (node, inside) => {
    if (node.type === 'text') {
      if (inside && spans.at(-1)?.[1] === at && spans.at(-1)[2] === inside) spans.at(-1)[1] += node.value.length;
      else if (inside) spans.push([at, at + node.value.length, inside]);
      at += node.value.length;
      return;
    }
    const own = node.properties?.['data-diff-span'] != null ? node : inside;
    for (const child of node.children ?? []) visit(child, own);
  };
  visit(row);
  return spans.map(([from, to]) => [from, to]);
}
const KIND = { context: 'context', 'change-addition': 'add', 'change-deletion': 'del' };
async function engineRows(diff) {
  const { unifiedContentAST } = await new DiffHunksRenderer(OPTIONS).asyncRender(diff);
  return unifiedContentAST.map(row => {
    const p = row.properties;
    if (p['data-separator'] != null) return { kind: 'hunk', text: textOf(row).trimEnd() };
    const kind = KIND[p['data-line-type']];
    if (p['data-no-newline'] != null) return { kind, eof: true, text: textOf(row) };
    return { kind, no: Number(p['data-line']), text: textOf(row).replace(/\r?\n$/, ''), spans: engineSpans(row) };
  });
}
function lightRows(diff) {
  return diffRows(diff).map(({ kind, eof, no, text, pair }) => kind === 'hunk' ? { kind, text } : eof ? { kind, eof, text }
    : { kind, no, text, spans: pair ? wordSpans(pair)[kind] : [] });
}

for (const [name, patch] of Object.entries(PATCHES)) test(`light rows match the diff engine: ${name}`, async () => {
  await preloadHighlighter({ themes: ['pierre-dark', 'pierre-light'], langs: ['typescript'], preferredHighlighter: 'shiki-js' });
  const parse = () => parsePatchFiles(patch, undefined, true).flatMap(p => p.files)[0];
  const expected = await engineRows(parse());
  assert.ok(expected.length > 1);
  assert.deepEqual(lightRows(parse()), expected);
});

/** Compares every pair of a block of `pairs` equal changes; how many token comparisons that took, and the pairs marked. */
function compareBlock(t, pairs, del, add) {
  const equals = t.mock.method(wordsWithSpaceDiff, 'equals');
  const rows = diffRows(parsePatchFiles(file('a.ts', `@@ -1,${pairs} +1,${pairs} @@\n${`-${del}\n`.repeat(pairs)}${`+${add}\n`.repeat(pairs)}`)).flatMap(p => p.files)[0]);
  const work = { left: 2 ** 18 };
  const marked = rows.filter(row => wordSpans(row.pair, work)[row.kind].length > 0).length;
  assert.equal(rows.length, 2 * pairs);
  return { compared: equals.mock.callCount(), marked: marked / 2 };
}

test('a pair with too many differing words stops early and shows no word marks', t => {
  // Unbounded, this one pair takes about 500,000 comparisons, and 100 of them 8 to 20 s.
  const { compared, marked } = compareBlock(t, 1, 'a,'.repeat(499), 'b;'.repeat(499));
  assert.equal(marked, 0);
  assert.ok(compared < 50_000, `${compared} comparisons`);
});

test('a block of dense pairs shares one comparison budget, and pairs past it show no word marks', t => {
  // 120 differing words each: every pair is within its own limit.
  const { compared, marked } = compareBlock(t, 250, 'a, '.repeat(60), 'b, '.repeat(60));
  assert.ok(marked > 0 && marked < 250, `${marked} marked`);
  assert.ok(compared < 1_000_000, `${compared} comparisons`);
});

test('a whole small diff of rewritten lines keeps every word mark', t => {
  assert.equal(compareBlock(t, 249, 'const before = load(first, second);', 'return after.save(third).then(done);').marked, 249);
});

test('only languages the native highlighter colors, and files today shows plain, use light rows', () => {
  for (const [name, language] of [['src/a.ts', 'ts'], ['a.mts', 'ts'], ['a.tsx', 'tsx'], ['a.mjs', 'js'], ['a.rs', 'rs'], ['a.py', 'py'], ['a.json', 'json'], ['a.css', 'css'], ['a.html', 'html'], ['a.sh', 'sh'], ['a.patch', 'diff']]) assert.equal(rowsLanguage(name), language, name);
  for (const name of ['LICENSE', 'notes/todo.txt', '.gitignore', 'data.unknownext']) assert.equal(rowsLanguage(name), '', name);
  for (const name of ['README.md', 'a.yaml', 'a.go', 'a.swift', 'Cargo.toml', 'Dockerfile', 'x.component.ts']) assert.equal(rowsLanguage(name), undefined, name);
});

test('queued highlights never touch hidden rows and paint a remounted row once', async t => {
  let observe, staleReads = 0;
  const blocks = [], painted = [], pending = Promise.withResolvers();
  const element = () => ({
    dataset: {}, style: { setProperty() {} }, children: [], setAttribute() {},
    append(...nodes) { this.children.push(...nodes); },
    replaceChildren(...nodes) { this.children = nodes; },
    get isConnected() { if (this.hidden) staleReads++; return !this.hidden; },
  });
  globalThis.document = { createElement: element };
  globalThis.getComputedStyle = () => ({ fontSize: '14px' });
  globalThis.IntersectionObserver = class {
    constructor(callback) { observe = callback; }
    observe(target) { blocks.push(target); }
  };
  t.after(() => { delete globalThis.document; delete globalThis.getComputedStyle; delete globalThis.IntersectionObserver; });
  const rows = Array.from({ length: 501 }, (_, i) => ({ kind: 'add', text: String(i) }));
  mountDiffRows(element(), rows, 'ts', element(), {
    compile: () => pending.promise,
    forget(code) { code.hidden = true; },
    paint(code) { painted.push(code); },
  });
  const toggle = (target, isIntersecting) => observe([{ target, isIntersecting }]);
  observe([{ target: blocks[0], isIntersecting: true }, { target: blocks[0], isIntersecting: false }]);
  assert.equal(blocks[0].children.length, 0);
  toggle(blocks[0], true);
  toggle(blocks[1], true);
  await Promise.resolve();
  toggle(blocks[0], false);
  toggle(blocks[1], false);
  toggle(blocks[0], true);
  pending.resolve([]);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(staleReads, 0);
  assert.deepEqual(painted, blocks[0].children.slice(1).map(row => row.children[1]));
});

test('the light rows bundle none of the diff engine', async () => {
  const { build } = await import('vite');
  const entry = fileURLToPath(new URL('../src/changes-rows.ts', import.meta.url));
  const result = await build({ configFile: false, logLevel: 'silent', build: { write: false, target: 'es2022', lib: { entry, formats: ['es'], fileName: 'rows' } } });
  const chunks = [result].flat().flatMap(item => item.output).filter(item => item.type === 'chunk');
  const modules = chunks.flatMap(chunk => Object.entries(chunk.modules)).filter(([, module]) => module.renderedLength > 0).map(([id]) => id);
  assert.deepEqual(modules.filter(id => /shiki|oniguruma|hast-util|\/worker\/|\/highlighter\/|\/renderers\//.test(id)), []);
  assert.ok(chunks.reduce((sum, chunk) => sum + chunk.code.length, 0) < 80_000);
});
