import test from 'node:test';
import assert from 'node:assert/strict';
import { MAX_BYTES, sanitizeUserCss } from '../src/user-stylesheet-css.ts';

test('a local stylesheet keeps its ordinary rules', () => {
  const css = ':root{--pane-tint:#101418}\n.panel{background:var(--pane-tint);font-size:13px}';
  assert.equal(sanitizeUserCss(css), css);
});

test('imports would reach the network, so they are removed and later rules stay', () => {
  const css = '@import url("https://fonts.example/x.css");\n@IMPORT \'other.css\' screen;\nbody{letter-spacing:0.1px}';
  assert.equal(sanitizeUserCss(css), '\n\nbody{letter-spacing:0.1px}');
});

test('remote urls become none; data and relative urls stay', () => {
  const css = ".a{background:url(https://example.com/x.png)}\n.b{background:url('//cdn.example/x.png')}\n.c{background:url(./local.png)}\n.d{background:url(data:image/png;base64,AAAA)}";
  assert.equal(
    sanitizeUserCss(css),
    ".a{background:none}\n.b{background:none}\n.c{background:url(./local.png)}\n.d{background:url(data:image/png;base64,AAAA)}",
  );
});

test('a closing style tag in any case cannot end the injected element', () => {
  assert.equal(sanitizeUserCss('.a{content:"</style>"}'), '.a{content:"<\\/style>"}');
  assert.equal(sanitizeUserCss('.a{content:"</STYLE>"}'), '.a{content:"<\\/style>"}');
});

test('an oversized file is cut, never leaving half a surrogate pair', () => {
  assert.equal(sanitizeUserCss('a'.repeat(MAX_BYTES + 50)).length, MAX_BYTES);
  const pairs = sanitizeUserCss('🐼'.repeat(MAX_BYTES));
  assert.ok(pairs.length <= MAX_BYTES);
  assert.doesNotMatch(pairs, /[\uD800-\uDBFF]$/);
});
