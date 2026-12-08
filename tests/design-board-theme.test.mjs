// The Preview color-scheme rewrite (applyPreviewColorScheme → rewriteStyleTags in src/design-board-theme.ts) runs over
// a document that injectDesignSystem has already sanitized, so it must never change markup structure. The old regex
// (`<style\b[^>]*>…</style>`) also matched `<style-x>` and let `(prefers-color-scheme/*</svg>*/:dark)` delete the
// `</svg>` inside a CSS comment, moving a later `<style>` into SVG where `&#117;rl(` decodes to a live `url(` loader.
// These checks model just enough of the HTML parser (raw-text elements, SVG/MathML foreign content, character
// references in foreign text) to see that, independent of the corpus checker's regexes.
import test from "node:test";
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { compileTokensCss, DEFAULT_TOKENS, injectDesignSystem } from "../src/design-tokens.ts";
import { applyPreviewColorScheme, rewritePrefersColorSchemeCss } from "../src/design-board-theme.ts";

const corpus = JSON.parse(await readFile(new URL("./fixtures/design-sanitizer-corpus.json", import.meta.url), "utf8"));
const TOKENS = compileTokensCss(DEFAULT_TOKENS);
const E = "https://evil.example";
const SCHEME_META = /<meta data-pandacode-color-scheme name="color-scheme" content="(?:light|dark)">/;
const POLICY_META = /<meta data-pandacode-policy [^>]*>/;

const RAW_TEXT = new Set(["style", "script", "xmp", "textarea", "title", "noembed", "noframes", "iframe", "noscript"]);
const HTML_INTEGRATION = new Set(["foreignobject", "desc", "title", "mi", "mo", "mn", "ms", "mtext", "annotation-xml"]);
const NAMED_REFS = { quot: '"', apos: "'", amp: "&", lt: "<", gt: ">", lpar: "(", rpar: ")", colon: ":", sol: "/" };
const decode = text => text.replace(/&(?:#[xX]([0-9a-fA-F]+)|#([0-9]+)|([a-zA-Z]+));?/g, (match, hex, dec, named) => {
  if (named) return NAMED_REFS[named.toLowerCase()] ?? match;
  const code = hex ? parseInt(hex, 16) : Number(dec);
  return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : "\uFFFD";
});
const LOADER = /@import|\b(?:url|image|image-set|-webkit-image-set|cross-fade|element|src)\(\s*["']?\s*(?:[a-z][a-z0-9+.-]*:|\/\/)/i;
function cssLoads(css) {
  const plain = css.replace(/\/\*[\s\S]*?(?:\*\/|$)/g, " ")
    .replace(/\\([0-9a-fA-F]{1,6})[\t\n\f\r ]?/g, (_, hex) => String.fromCodePoint(Math.min(parseInt(hex, 16) || 0xfffd, 0x10ffff)))
    .replaceAll("\\", "");
  return LOADER.test(plain);
}

/** A small HTML tree builder: `elements` lists every element as `ns:name@depth` in document order, `stylesheets`
 *  every style element's CSS as the browser would read it (raw text in HTML, decoded text nodes in SVG/MathML). */
function parse(html) {
  const elements = [], stylesheets = [], stack = [];
  const ns = () => {
    const top = stack.at(-1);
    return !top || top.ns === "html" || HTML_INTEGRATION.has(top.name) ? "html" : "foreign";
  };
  let at = 0;
  const text = chunk => { const top = stack.at(-1); if (top?.ns === "foreign" && top.name === "style") top.css += decode(chunk); };
  while (at < html.length) {
    const lt = html.indexOf("<", at);
    if (lt < 0) { text(html.slice(at)); break; }
    text(html.slice(at, lt));
    if (html.startsWith("<!--", lt)) { const close = html.indexOf("-->", lt + 2); at = close < 0 ? html.length : close + 3; continue; }
    const tag = /^<(\/?)([A-Za-z][^\t\n\f\r />]*)((?:"[^"]*"|'[^']*'|[^'">])*)>/.exec(html.slice(lt));
    if (!tag) {
      if (/^<[!?/]/.test(html.slice(lt))) { const close = html.indexOf(">", lt); at = close < 0 ? html.length : close + 1; continue; }
      text("<"); at = lt + 1; continue;
    }
    at = lt + tag[0].length;
    const name = tag[2].toLowerCase();
    if (tag[1]) {
      const index = stack.findLastIndex(entry => entry.name === name);
      if (index >= 0) for (const entry of stack.splice(index)) if (entry.ns === "foreign" && entry.name === "style") stylesheets.push(entry.css);
      continue;
    }
    const space = name === "svg" || name === "math" ? "foreign" : ns();
    elements.push(`${space}:${name}@${stack.length}`);
    if (space === "html" && RAW_TEXT.has(name)) {
      const close = html.toLowerCase().indexOf(`</${name}`, at);
      if (name === "style") stylesheets.push(html.slice(at, close < 0 ? html.length : close));
      at = close < 0 ? html.length : html.indexOf(">", close) + 1 || html.length;
      continue;
    }
    if (space === "foreign" && /\/\s*$/.test(tag[3])) continue;
    if (space === "html" && /^(?:area|base|br|col|embed|hr|img|input|link|meta|source|track|wbr)$/.test(name)) continue;
    stack.push({ name, ns: space, css: "" });
  }
  for (const entry of stack) if (entry.ns === "foreign" && entry.name === "style") stylesheets.push(entry.css);
  return { elements, stylesheets };
}

/** Boards built to break the rewrite: fake style elements, markup inside a feature's comment, foreign wrappers. */
const loader = n => `<style>body{background:&#117;rl(${E}/t${n}.png)}</style>`;
const BOARDS = [
  ...corpus.entries.filter(entry => entry.category === "color-scheme-rewrite").map(entry => [entry.id, entry.html]),
  ["verbatim-exploit", `<svg><style-x></style-x>@media (prefers-color-scheme/*</svg>*/:dark){}<style>body{background:&#117;rl(http://attacker/x)}</style>`],
  ["style-colon-name", `<svg><style:x></style:x>@media (prefers-color-scheme/*</svg>*/:light){}${loader(1)}`],
  ["stylesheet-name", `<svg><stylesheet></stylesheet>@media (prefers-color-scheme/*</svg>*/:dark){}${loader(2)}`],
  ["style-x-with-attrs", `<svg><style-x media="all" title='a>b'></style-x>@media (prefers-color-scheme/*</svg>*/:dark){}${loader(3)}`],
  ["math-annotation", `<math><annotation-xml><style-x></style-x>@media (prefers-color-scheme/*</annotation-xml></math>*/:dark){}</annotation-xml></math>${loader(4)}`],
  ["nested-svg-math", `<svg><g><style-x></style-x>@media (prefers-color-scheme/*</g></svg>*/:light){}</g></svg><math>${loader(5)}</math>`],
  ["entity-hex-svg", `<svg><style-x></style-x>@media (prefers-color-scheme/*</svg>*/:dark){}<style>body{background:&#x75;&#x72;&#x6c;(${E}/t6.png)}</style>`],
  ["two-fake-styles", `<svg><style-x></style-x>@media (prefers-color-scheme/*</svg>*/:dark){}<stylex>@media (prefers-color-scheme/*</stylex>*/:light){}</stylex>${loader(7)}`],
  ["real-style-then-fake", `<style>@media (prefers-color-scheme: dark){p{color:#fff}}</style><svg><style-x></style-x>@media (prefers-color-scheme/*</svg>*/:dark){}${loader(8)}`],
];

const variants = html => [html, `<style>@media (prefers-color-scheme: dark){body{color:#fff}}</style>${html}`];

test("preview color-scheme rewrites never change element structure or wake a loader", () => {
  const failures = [];
  for (const [id, board] of BOARDS) for (const html of variants(board)) for (const base of ["light", "dark"]) {
    const injected = injectDesignSystem(html, TOKENS, base);
    const before = parse(injected.replace(POLICY_META, ""));
    for (const preview of ["light", "dark"]) {
      const output = applyPreviewColorScheme(injected, preview);
      const after = parse(output.replace(POLICY_META, "").replace(SCHEME_META, ""));
      const where = `${id} base=${base} preview=${preview}`;
      if (JSON.stringify(after.elements) !== JSON.stringify(before.elements))
        failures.push(`${where}: element structure changed\n  before: ${before.elements.join(" ")}\n  after:  ${after.elements.join(" ")}`);
      const strip = text => text.replace(POLICY_META, "").replace(SCHEME_META, "").replace(/[^<>&"']/g, "");
      if (strip(output) !== strip(injected)) failures.push(`${where}: markup-significant characters changed`);
      const live = after.stylesheets.filter(cssLoads);
      if (live.length) failures.push(`${where}: live loader ${live[0]}`);
      if (!SCHEME_META.test(output)) failures.push(`${where}: preview meta missing`);
    }
  }
  assert.deepEqual(failures, []);
});

test("the structure model sees the old rewrite's breakout", () => {
  // What the pre-fix rewrite produced for the verbatim exploit: `</svg>` deleted with the comment.
  const broken = `<svg><style-x></style-x>@media /*pc-pcs:dark*/(min-width: 0px){}<style>body{background:&#117;rl(http://attacker/x)}</style>`;
  const sound = `<svg><style-x></style-x>@media (prefers-color-scheme/*</svg>*/:dark){}<style>body{background:&#117;rl(http://attacker/x)}</style>`;
  assert.ok(parse(broken).stylesheets.some(cssLoads), "the moved <style> decodes to a live url(");
  assert.ok(!parse(sound).stylesheets.some(cssLoads), "in HTML the <style> stays raw text");
  assert.notDeepEqual(parse(broken).elements, parse(sound).elements);
  // What the pre-fix sanitizer produced for `<svg></svg data-pandacode-tokens><style>...`: `</svg>` dropped.
  const brokenEndMarker = `<svg><style>body{background:&#117;rl(http://attacker/x);filter:&#98;lur(40px)}</style>`;
  const brokenParsed = parse(brokenEndMarker);
  assert.ok(brokenParsed.stylesheets.some(cssLoads), "dropped </svg> decodes &#117;rl( to a live url(");
  assert.ok(brokenParsed.stylesheets.some(css => /blur\(\s*40px\s*\)/i.test(css)), "dropped </svg> decodes &#98;lur(40px)");
});

test("closing-tag and start-tag reserved markers preserve structure and never wake loaders or bypass budgets", () => {
  // Valid minimal PNG header declaring 4097x1 (exceeds the 4096px dimension budget).
  const png4097 = Buffer.from([
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a,
    0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x10, 0x01, 0x00, 0x00, 0x00, 0x01,
    0x08, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
  ]).toString("base64");
  const png4097Data = `data:image/png;base64,${png4097}`;
  const cases = [
    ["closing-svg-marker-tokens", `<svg></svg data-pandacode-tokens><style>body{background:&#117;rl(${E}/e1.png);background-image:&#117;rl(${png4097Data});filter:&#98;lur(40px)}</style><p>ok</p>`, "html:p@1"],
    ["closing-svg-marker-value", `<svg></svg data-pandacode-tokens="1"><style>body{background:&#117;rl(${E}/e2.png);filter:&#98;lur(40px)}</style><p>ok</p>`, "html:p@1"],
    ["closing-math-marker-policy", `<math></math data-pandacode-policy><style>body{background:&#117;rl(${E}/e3.png);filter:&#98;lur(40px)}</style><p>ok</p>`, "html:p@1"],
    ["closing-foreignobject-marker-viewport", `<svg><foreignObject></foreignObject data-pandacode-viewport></svg><style>body{background:&#117;rl(${E}/e4.png);filter:&#98;lur(40px)}</style><p>ok</p>`, "html:p@1"],
    ["closing-svg-marker-uppercase", `<SVG></SVG DATA-PANDACODE-TOKENS><STYLE>body{background:&#x75;rl(${E}/e5.png);filter:&#98;lur(40px)}</STYLE><p>ok</p>`, "html:p@1"],
    ["closing-svg-marker-with-other-attrs", `<svg></svg class="a" data-pandacode-color-scheme="dark" onclick="alert(1)"><style>body{background:&#117;rl(${E}/e6.png);filter:&#98;lur(40px)}</style><p>ok</p>`, "html:p@1"],
    ["closing-math-marker-uppercase-attrs", `<MATH></MATH ID="m" DATA-PANDACODE-VIEWPORT="1"><STYLE>body{background:&#117;rl(${E}/e7.png);filter:&#98;lur(40px)}</STYLE><p>ok</p>`, "html:p@1"],
    ["opening-svg-marker-tokens", `<svg data-pandacode-tokens><style>body{background:&#117;rl(${E}/e8.png);filter:&#98;lur(40px)}</style></svg><p>ok</p>`, "html:p@1"],
  ];
  const failures = [];
  for (const [id, board, expectedParagraph] of cases) for (const html of variants(board)) for (const base of ["light", "dark"]) {
    const injected = injectDesignSystem(html, TOKENS, base);
    const before = parse(injected.replace(POLICY_META, ""));
    for (const preview of ["light", "dark"]) {
      const output = applyPreviewColorScheme(injected, preview);
      const bodyOnly = output.replace(POLICY_META, "").replace(SCHEME_META, "");
      const after = parse(bodyOnly);
      const where = `${id} base=${base} preview=${preview}`;
      if (JSON.stringify(after.elements) !== JSON.stringify(before.elements))
        failures.push(`${where}: element structure changed\n  before: ${before.elements.join(" ")}\n  after:  ${after.elements.join(" ")}`);
      if (!after.elements.includes(expectedParagraph) || after.elements.some(e => e.startsWith("foreign:style@") || e.startsWith("foreign:p@")))
        failures.push(`${where}: expected ${expectedParagraph} with no foreign style/p, got ${after.elements.join(" ")}`);
      if (/<\/[a-z][^\t\n\f\r />]*\s+[^>]*>/i.test(bodyOnly))
        failures.push(`${where}: end tag kept attributes`);
      // Only Studio's injected `<style data-pandacode-tokens>` may carry a `data-pandacode-*` attribute.
      const withoutStudioTokens = bodyOnly.replace(/<style data-pandacode-tokens>[\s\S]*?<\/style>/, "");
      if (/data-pandacode-/i.test(withoutStudioTokens))
        failures.push(`${where}: author data-pandacode-* attribute survived`);
      const live = after.stylesheets.filter(cssLoads);
      if (live.length) failures.push(`${where}: live loader ${live[0]}`);
      const uncappedBlur = after.stylesheets.filter(css => /blur\(\s*40px\s*\)/i.test(css));
      if (uncappedBlur.length) failures.push(`${where}: uncapped blur(40px) decoded: ${uncappedBlur[0]}`);
      const oversizedPng = after.stylesheets.filter(css => /\burl\(\s*data:image\/png;base64,/i.test(css));
      if (oversizedPng.length) failures.push(`${where}: oversized 4097x1 PNG data URL decoded: ${oversizedPng[0]}`);
    }
  }
  assert.deepEqual(failures, []);
});

test("real <style> elements are still rewritten for both preview themes", () => {
  const html = `<style>@media screen and (prefers-color-scheme: dark){a{color:red}}</style><p>x</p><STYLE media=all>@media (prefers-color-scheme /* c */ : light){i{color:blue}}</STYLE><style/>@media (prefers-color-scheme:dark){b{}}</style>`;
  for (const base of ["light", "dark"]) {
    const injected = injectDesignSystem(html, TOKENS, base);
    const dark = applyPreviewColorScheme(injected, "dark"), light = applyPreviewColorScheme(injected, "light");
    assert.match(dark, /@media screen and \/\*pc-pcs:dark\*\/\(min-width: 0px\)\{a\{color:red\}\}/);
    assert.match(dark, /@media \/\*pc-pcs:light\*\/\(max-width: 0px\)\{i\{color:blue\}\}/);
    assert.match(light, /@media screen and \/\*pc-pcs:dark\*\/\(max-width: 0px\)/);
    assert.match(light, /@media \/\*pc-pcs:light\*\/\(min-width: 0px\)/);
    assert.doesNotMatch(dark, /prefers-color-scheme: dark\)\{a/);
    // Re-applying flips the markers (the Studio toggles the theme on the same document).
    assert.match(applyPreviewColorScheme(dark, "light"), /@media screen and \/\*pc-pcs:dark\*\/\(max-width: 0px\)/);
  }
});

test("look-alike tags, comments and raw-text elements are not treated as style bodies", () => {
  const doc = body => `<!doctype html>\n<html data-theme="light"><head><style data-pandacode-tokens>:root{}</style></head><body>${body}</body></html>`;
  const feature = "@media (prefers-color-scheme: dark){p{}}";
  for (const body of [
    `<style-x>${feature}</style-x>`, `<stylex>${feature}</stylex>`, `<style.x>${feature}</style.x>`, `<style:x>${feature}</style:x>`,
    `<!-- <style>${feature}</style> -->`, `<!--x<style>${feature}</style>-->`, `<!--<style>${feature}</style>--!>`, `<textarea><style>${feature}</style></textarea>`,
    `<p title="<style>${feature}</style>">x</p>`, `<title><style>${feature}</style></title>`, `<script type="x"><style>${feature}</style></script>`,
    `<?pi <style>?>${feature}`, `<p>${feature}</p>`,
  ]) {
    const source = doc(body);
    assert.equal(applyPreviewColorScheme(source, "dark").replace(SCHEME_META, "").replace(/:root\{color-scheme:[^\n]*\n/, ""), source, body);
  }
  // `<!-->` is a complete comment, so the style after it is real.
  assert.match(applyPreviewColorScheme(doc(`<!--><style>${feature}</style>`), "dark"), /pc-pcs:dark/);
  // A style body holding tag-like `<` (markup in SVG/MathML) is left alone; range syntax `<` is not tag-like.
  assert.doesNotMatch(applyPreviewColorScheme(doc(`<style>/* <b> */${feature}</style>`), "dark"), /pc-pcs/);
  assert.match(applyPreviewColorScheme(doc(`<style>@media (width < 600px) and (prefers-color-scheme: dark){p{}}</style>`), "dark"), /pc-pcs:dark/);
});

test("rewritePrefersColorSchemeCss never replaces a span holding markup-significant characters", () => {
  for (const css of [
    "@media (prefers-color-scheme/*</svg>*/:dark){}", "@media (prefers-color-scheme/*<p>*/:light){}",
    "@media (prefers-color-scheme/*&lt;*/:dark){}", "@media (prefers-color-scheme/*\"*/:dark){}",
    "@media (prefers-color-scheme/*'*/:dark){}", "@media (prefers-color-scheme:/*>*/dark){}",
  ]) for (const theme of ["light", "dark"]) assert.equal(rewritePrefersColorSchemeCss(css, theme), css, css);
  // Comments without markup still go, and an escaped `\(` is not a feature.
  assert.equal(rewritePrefersColorSchemeCss("@media (prefers-color-scheme /* x */ : dark){}", "dark"), "@media /*pc-pcs:dark*/(min-width: 0px){}");
  assert.equal(rewritePrefersColorSchemeCss("@media \\(prefers-color-scheme:dark){}", "dark"), "@media \\(prefers-color-scheme:dark){}");
});
