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

test('a file that ends inside url( still loses the remote url', () => {
  assert.equal(sanitizeUserCss('.a{background:url(https://example.com/x.png'), '.a{background:none');
  assert.equal(sanitizeUserCss('.a{background:url("https://example.com/x.png'), '.a{background:none');
  assert.equal(sanitizeUserCss('.a{background:url(./local.png'), '.a{background:url(./local.png');
});

test('quoted urls may hold a closing paren without leaving a remote tail', () => {
  assert.equal(sanitizeUserCss('.a{background:url("https://example.com/a)b.png")}'), '.a{background:none}');
});

test('remote strings inside image-set() and src() become a local data url', () => {
  assert.equal(
    sanitizeUserCss('.a{background:image-set("https://example.com/a.png" 1x, "./b.png" 2x)}'),
    '.a{background:image-set("data:," 1x, "./b.png" 2x)}',
  );
  assert.equal(
    sanitizeUserCss(".a{background:-webkit-image-set('//cdn.example/a.png' 1x, url(https://x.example/b.png) 2x)}"),
    '.a{background:-webkit-image-set("data:," 1x, none 2x)}',
  );
  assert.equal(sanitizeUserCss('.a{background:src("https://example.com/a.png")}'), '.a{background:src("data:,")}');
  assert.equal(sanitizeUserCss('.a{background:image-set("https://example.com/a.png" type("image/png") 1x'), '.a{background:image-set("data:," type("image/png") 1x');
  const local = '.a{background:image-set("data:image/png;base64,AAAA" 1x, "./b.png" 2x)}';
  assert.equal(sanitizeUserCss(local), local);
});

test('css escapes cannot hide url, import or image-set', () => {
  assert.equal(sanitizeUserCss('.a{background:u\\72l(https://example.com/x.png)}'), '.a{background:none}');
  assert.equal(sanitizeUserCss('.a{background:\\75 \\52 \\6c(https://example.com/x.png)}'), '.a{background:none}');
  assert.equal(sanitizeUserCss('.a{background:\\u\\r\\l(https://example.com/x.png)}'), '.a{background:none}');
  assert.equal(sanitizeUserCss('@\\69mport "https://example.com/x.css";.b{color:red}'), '.b{color:red}');
  assert.equal(sanitizeUserCss('@\\000069 \\M\\PORT url(x.css);.b{color:red}'), '.b{color:red}');
  assert.equal(sanitizeUserCss('.a{background:im\\61ge-set("https://example.com/a.png" 1x)}'), '.a{background:im\\61ge-set("data:," 1x)}');
});

test('escapes, tabs and backslashes cannot disguise a remote url as a local one', () => {
  for (const url of ['\\68ttps://example.com/x.png', 'https\\3a //example.com/x.png', '"\\68ttps://example.com/x.png"', '\\2f \\2f example.com/x.png', 'ht\\9tps://example.com/x.png', "'\\\\\\\\example.com/x.png'", 'HTTP://example.com/x.png', 'ftp://example.com/x.png']) {
    assert.equal(sanitizeUserCss(`.a{background:url(${url})}`), '.a{background:none}', url);
  }
});

test('escaped selectors and ordinary functions are left alone', () => {
  const css = '.md\\:flex{display:flex}\n.w-\\[10px\\]{width:10px}\n.a{background:linear-gradient(red,blue);content:"https://example.com"}';
  assert.equal(sanitizeUserCss(css), css);
});
