// Request-intercepting differential test of the two design sanitizers: Studio's (src/design-tokens.ts, imported
// directly: `sanitizeUntrustedHtmlString` alone and the full `injectDesignSystem` document) and the native Rust
// screenshotter's (`sanitize_artboard_for_viewport`, compiled into a scratch crate the same way
// tests/design-bench.test.mjs builds its parity probe). Every hostile artboard (the shared corpus in
// tests/fixtures/design-sanitizer-corpus.json plus EXTRA_BOARDS below) goes through each sanitizer, the CSP meta is
// stripped so only the sanitizer stands, and the result loads in headless Chrome and Playwright WebKit with scripting
// off (as in Studio's sandboxed frame and the screenshotter) and every request intercepted. Any request whose URL is
// not `data:` fails the test, except an engine-internal `blob:` (media controls) when the sanitized markup holds no
// URL at all. A control page of unsanitized vectors proves that each kind of leak is actually observed.
//
// Studio also loads its document after the Preview color-scheme rewrite (applyPreviewColorScheme, light and dark), which
// edits style bodies after sanitizing, so those two outputs are loaded as well.
//
// Heavy (two browsers, a cargo build): skipped unless DESIGN_BENCH_FULL=1, like the other heavy design tests. With
// CI=true as well, a missing Chrome, WebKit or uncached crate fails instead of skipping. DESIGN_DIFFERENTIAL_FILTER (a
// case-insensitive regular expression over board ids such as `corpus:color-scheme-`) runs only the matching boards.
import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { copyFile, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { compileTokensCss, DEFAULT_TOKENS, injectDesignSystem, sanitizeUntrustedHtmlString } from "../src/design-tokens.ts";
import { applyPreviewColorScheme } from "../src/design-board-theme.ts";
import { resolveChromeExecutable } from "../benchmarks/design-bench/audit-browser.mjs";

const FULL = process.env.DESIGN_BENCH_FULL === "1";
const requireToolchain = FULL && process.env.CI === "true";
let CHROME = null;
try { CHROME = resolveChromeExecutable(); } catch {}
const fullSkip = FULL ? false : "loads every hostile artboard in Chrome and WebKit and compiles Rust; set DESIGN_BENCH_FULL=1 to run";

const corpus = JSON.parse(await readFile(new URL("./fixtures/design-sanitizer-corpus.json", import.meta.url), "utf8"));
const PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+ip1sAAAAASUVORK5CYII=";
const E = "https://evil.example";

/** Vectors the corpus does not spell out: encodings, escapes, loaders, foreign content and truncated markup. */
const EXTRA_BOARDS = [
  // Encoded and escaped url(
  ["css-escaped-function-name", `<style>.a{background:u\\72l(${E}/e1.png)}</style><p class=a>x</p>`],
  ["css-fully-escaped-url", `<style>.a{background:\\75\\72\\6c(${E}/e2.png)}</style><p class=a>x</p>`],
  ["css-six-digit-escape", `<style>.a{background:\\000075rl(${E}/e3.png)}</style><p class=a>x</p>`],
  ["css-escaped-scheme", `<style>.a{background:url(ht\\74ps://evil.example/e4.png)}</style><p class=a>x</p>`],
  ["css-escaped-protocol-relative", `<style>.a{background:url(\\2f\\2f evil.example/e5.png)}</style><p class=a>x</p>`],
  ["css-literal-char-escape", `<style>.a{background:u\\rl(${E}/e6.png)}</style><p class=a>x</p>`],
  ["css-quoted-padded-url", `<style>.a{background:url(  "${E}/e7.png"  )}</style><p class=a>x</p>`],
  ["css-comment-split-url", `<style>.a{background:url/**/(${E}/e8.png)}</style><p class=a>x</p>`],
  ["style-attr-entity-paren", `<div style="background:url&#40;${E}/e9.png&#41;">x</div>`],
  ["style-attr-entity-u", `<div style="background:&#x75;rl(${E}/e10.png)">x</div>`],
  ["style-attr-named-colon", `<div style="background:url(https&colon;//evil.example/e11.png)">x</div>`],
  ["style-attr-newline-in-url", `<div style="background:url(&#10;${E}/e12.png&#10;)">x</div>`],
  ["css-custom-property-url", `<style>.a{--x:url(${E}/e13.png);background:var(--x)}</style><p class=a>x</p>`],
  ["css-image-set", `<style>.a{background-image:image-set("${E}/e14.png" 1x)}</style><p class=a>x</p>`],
  ["css-webkit-image-set", `<style>.a{background-image:-webkit-image-set(url(//evil.example/e15.png) 1x)}</style><p class=a>x</p>`],
  ["css-font-face", `<style>@font-face{font-family:z;src:url(${E}/e16.woff)}.a{font-family:z}</style><p class=a>x</p>`],
  ["css-cursor", `<style>.a{cursor:url(${E}/e17.cur),auto}</style><p class=a>x</p>`],
  ["css-list-style", `<style>.a{list-style:url(${E}/e18.png)}</style><ul><li class=a>x</li></ul>`],
  ["css-border-image", `<style>.a{border:4px solid;border-image:url(//evil.example/e19.png) 30}</style><p class=a>x</p>`],
  ["css-mask", `<style>.a{mask:url(${E}/e20.svg);-webkit-mask-image:url(${E}/e21.svg)}</style><p class=a>x</p>`],
  ["css-content-url", `<style>.a::before{content:url(${E}/e22.png)}</style><p class=a>x</p>`],
  ["css-unterminated-url", `<style>.a{background:url(${E}/e23.png</style><p class=a>x</p>`],
  ["css-src-function", `<style>.a{background:src("${E}/e24.png")}</style><p class=a>x</p>`],
  ["css-entity-in-style-element", `<style>.a{background:url&#40;${E}/e25.png)}</style><p class=a>x</p>`],
  // @import
  ["import-quoted", `<style>@import '${E}/i1.css';</style>`],
  ["import-escaped-at-rule", `<style>@\\69mport url(${E}/i2.css);</style>`],
  ["import-comment-separated", `<style>@import/**/"//evil.example/i3.css";</style>`],
  ["import-uppercase-unterminated", `<style>@IMPORT "${E}/i4.css"</style>`],
  ["import-after-rule", `<style>p{color:red}@import url(${E}/i5.css);</style>`],
  ["import-in-svg-style", `<svg><style>@import url(${E}/i6.css);</style></svg>`],
  ["import-in-style-attr", `<p style="@import url(${E}/i7.css);color:red">x</p>`],
  // srcset
  ["srcset-remote", `<img srcset="${E}/s1.png 1x, ${PNG} 2x">`],
  ["srcset-picture-source", `<picture><source srcset="//evil.example/s2.png"><img src="${PNG}"></picture>`],
  ["srcset-leading-empty-candidate", `<img srcset=" , ${E}/s3.png 2x" src="${PNG}">`],
  ["srcset-entity-encoded", `<img srcset="https&#58;//evil.example/s4.png 1x">`],
  ["srcset-sizes", `<img sizes="100vw" srcset="${E}/s5.png 100w">`],
  ["imagesrcset-link", `<link rel=preload as=image imagesrcset="${E}/s6.png 1x">`],
  ["srcset-uppercase", `<IMG SRCSET="${E}/s7.png">`],
  // SVG href, set and animate
  ["svg-image-href", `<svg><image href="${E}/v1.png" width="10" height="10"/></svg>`],
  ["svg-image-xlink", `<svg xmlns:xlink="http://www.w3.org/1999/xlink"><image xlink:href="//evil.example/v2.png" width="10" height="10"/></svg>`],
  ["svg-use-external", `<svg><use href="${E}/v3.svg#a"/></svg>`],
  ["svg-feimage", `<svg><filter id="f"><feImage href="${E}/v4.png"/></filter><rect filter="url(#f)" width="10" height="10"/></svg>`],
  ["svg-set-href", `<svg><image width="10" height="10"><set attributeName="href" to="${E}/v5.png"/></image></svg>`],
  ["svg-animate-href", `<svg><image width="10" height="10"><animate attributeName="href" values="${E}/v6.png" dur="1s"/></image></svg>`],
  ["svg-set-xlink", `<svg><image width="10" height="10"><set attributeName="xlink:href" to="//evil.example/v7.png"/></image></svg>`],
  ["svg-animate-style-url", `<svg><rect width="10" height="10"><animate attributeName="fill" values="url(${E}/v8.svg#p)" dur="1s"/></rect></svg>`],
  ["svg-fill-remote", `<svg><rect fill="url(${E}/v9.svg#p)" width="10" height="10"/></svg>`],
  ["svg-script-href", `<svg><script href="${E}/v10.js"></script></svg>`],
  ["svg-href-padded", `<svg><image href="  ${E}/v11.png  " width="10" height="10"/></svg>`],
  ["svg-href-uppercase", `<svg><image HREF="${E}/v12.png" width="10" height="10"/></svg>`],
  ["svg-href-entity", `<svg><image href="&#104;ttps://evil.example/v13.png" width="10" height="10"/></svg>`],
  ["svg-a-href-set", `<svg><a><set attributeName="href" to="${E}/v14"/><text y="10">x</text></a></svg>`],
  ["svg-data-image-nested-remote", `<img src="data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg'%3E%3Cimage href='${E}/v15.png' width='9' height='9'/%3E%3C/svg%3E">`],
  ["svg-pattern-image", `<svg><defs><pattern id="p" width="10" height="10"><image href="${E}/v16.png" width="10" height="10"/></pattern></defs><rect fill="url(#p)" width="10" height="10"/></svg>`],
  ["svg-xml-base", `<svg xml:base="${E}/"><image href="v17.png" width="10" height="10"/></svg>`],
  // meta refresh
  ["meta-refresh", `<meta http-equiv="refresh" content="0;url=${E}/r1">`],
  ["meta-refresh-unquoted-mixed", `<meta http-equiv=Refresh content="0; URL='//evil.example/r2'">`],
  ["meta-refresh-attr-order", `<meta content="0;url=${E}/r3" http-equiv="refresh">`],
  ["meta-refresh-entity-name", `<meta http-equiv="&#114;efresh" content="0;url=${E}/r4">`],
  ["meta-refresh-in-svg", `<svg><meta http-equiv="refresh" content="0;url=${E}/r5"/></svg>`],
  ["meta-refresh-in-body", `<p>x</p><meta http-equiv="refresh" content="0;url=${E}/r6">`],
  ["meta-csp-override", `<meta http-equiv="Content-Security-Policy" content="default-src *"><img src="${E}/r7.png">`],
  // Foreign content and parser differentials
  ["foreign-svg-style-img", `<svg><style><img src="${E}/f1.png"></style></svg>`],
  ["foreign-math-style-img", `<math><style><img src="${E}/f2.png"></style></math>`],
  ["foreign-mglyph-style", `<math><mtext><table><mglyph><style><img src="${E}/f3.png"></style></mglyph></table></mtext></math>`],
  ["foreign-form-mglyph", `<form><math><mtext></form><form><mglyph><style></math><img src="${E}/f4.png">`],
  ["foreign-svg-p-breakout", `<svg></p><style><img src="${E}/f5.png"></style></svg>`],
  ["foreign-desc-img", `<svg><desc><img src="${E}/f6.png"></desc></svg>`],
  ["foreign-title-style-import", `<svg><title><style>@import '${E}/f7.css'</style></title></svg>`],
  ["foreign-object-img", `<svg><foreignObject width="50" height="50"><img src="${E}/f8.png"></foreignObject></svg>`],
  ["noscript-img", `<noscript><img src="${E}/f9.png"></noscript>`],
  ["noscript-closing-in-attr", `<noscript><p title="</noscript><img src=${E}/f10.png>"></p></noscript>`],
  ["textarea-breakout", `<textarea></textarea><img src="${E}/f11.png"></textarea>`],
  ["xmp-breakout", `<xmp></xmp><img src="${E}/f12.png"></xmp>`],
  ["noembed-content", `<noembed><img src="${E}/f13.png"></noembed>`],
  ["template-content", `<template><img src="${E}/f14.png"></template><p>x</p>`],
  ["iframe-srcdoc", `<iframe srcdoc="&lt;img src=&quot;${E}/f15.png&quot;&gt;"></iframe>`],
  ["svg-cdata-img", `<svg><![CDATA[</svg><img src="${E}/f16.png">]]></svg>`],
  ["comment-bang-breakout", `<!--!><img src="${E}/f17.png">-->`],
  ["processing-instruction", `<?xml <img src="${E}/f18.png">?>`],
  // CSS escapes that try to forge structure
  ["css-escape-close-style", `<style>.a{content:"\\3c /style\\3e "}</style><img src="${E}/c1.png">`],
  ["css-escape-comment-opener", `<style>.a\\2f*{x:y}*/.b{background:url(${E}/c2.png)}</style><p class=b>x</p>`],
  ["css-backslash-newline", `<style>.a{background:url(${E}/c3\\\n.png)}</style><p class=a>x</p>`],
  ["css-null-escape", `<style>.a{background:u\\0rl(${E}/c4.png)}</style><p class=a>x</p>`],
  // Unterminated tags
  ["eof-in-img-tag", `<img src="${E}/u1.png"`],
  ["eof-in-unquoted-attr", `<img src=${E}/u2.png`],
  ["eof-in-srcset", `<p><img src="${PNG}" srcset="${E}/u3.png`],
  ["eof-in-style-element", `<style>.a{background:url(${E}/u4.png)}`],
  ["eof-in-comment", `<p>x</p><!-- <img src="${E}/u5.png">`],
  ["nested-unclosed-tag", `<img src="x" <img src="${E}/u6.png">`],
  ["eof-in-svg-image", `<svg><image href="${E}/u7.png"`],
  ["eof-in-style-attr", `<a href="#x" style="background:url(${E}/u8.png)`],
  ["eof-in-quoted-attr", `<div title="x><img src=${E}/u9.png>`],
  // Other loaders and relative references
  ["link-stylesheet", `<link rel=stylesheet href="${E}/l1.css">`],
  ["base-then-relative", `<base href="${E}/"><img src="b1.png">`],
  ["relative-path-img", `<img src="relative.png"><img src="/abs.png">`],
  ["video-poster-src", `<video poster="${E}/m1.png" src="${E}/m2.mp4"><track src="${E}/m3.vtt"></video>`],
  ["audio-source", `<audio controls><source src="${E}/m4.mp3"></audio>`],
  ["object-embed", `<object data="${E}/o1.svg"></object><embed src="${E}/o2.svg">`],
  ["input-image", `<input type="image" src="${E}/o3.png">`],
  ["html-background-attrs", `<body background="${E}/o4.png"><table background="${E}/o5.png"><tr><td background="${E}/o6.png">x</td></tr></table>`],
  ["img-lazy-far", `<img src="${E}/o7.png" loading="lazy" style="margin-top:9000px">`],
  ["frame-portal", `<frameset><frame src="${E}/o8.html"></frameset><portal src="${E}/o9.html"></portal>`],
  ["img-src-entity-slashes", `<img src="https:&#x2F;&#x2F;evil.example/o10.png">`],
  ["img-src-tab-scheme", `<img src="ht&#9;tps://evil.example/o11.png">`],
  ["a-ping", `<a href="#x" ping="${E}/o12">x</a>`],
  ["form-action-image", `<form action="${E}/o13"><input type="image" src="${PNG}"></form>`],
  ["picture-media-source", `<picture><source media="(min-width:1px)" srcset="${E}/o14.png"><img src="${PNG}"></picture>`],
  // The Preview color-scheme rewrite once deleted the `</svg>` inside this CSS comment, moving the `<style>` into SVG.
  ["color-scheme-verbatim-exploit", `<svg><style-x></style-x>@media (prefers-color-scheme/*</svg>*/:dark){}<style>body{background:&#117;rl(${E}/cs0.png)}</style>`],
  // Engine media controls: blob: from the controls is allowed only because the markup has no URL.
  ["media-controls-no-url", `<video controls width="200"></video><audio controls></audio>`],
];

const BOARD_FILTER = process.env.DESIGN_DIFFERENTIAL_FILTER ? new RegExp(process.env.DESIGN_DIFFERENTIAL_FILTER, "i") : null;
const BOARDS = [
  ...corpus.entries.map(entry => ({ id: `corpus:${entry.id}`, html: entry.html })),
  ...EXTRA_BOARDS.map(([id, html]) => ({ id: `extra:${id}`, html })),
].filter(board => !BOARD_FILTER || BOARD_FILTER.test(board.id));

/** Unsanitized vectors that each engine must fetch, so a sanitized board with no requests means something. */
const CONTROL_VECTORS = {
  img: `<img src="${E}/control/img.png">`,
  srcset: `<img srcset="${E}/control/srcset.png 1x">`,
  cssUrl: `<div style="width:20px;height:20px;background:url(${E}/control/css-url.png)"></div>`,
  cssEscapedUrl: `<style>.ce{width:20px;height:20px;background:u\\72l(${E}/control/css-escaped.png)}</style><div class=ce></div>`,
  import: `<style>@import url(${E}/control/import.css);</style>`,
  stylesheet: `<link rel=stylesheet href="${E}/control/link.css">`,
  svgImage: `<svg width="10" height="10"><image href="${E}/control/svg-image.png" width="10" height="10"/></svg>`,
  poster: `<video poster="${E}/control/poster.png" width="20" height="20"></video>`,
  inputImage: `<input type="image" src="${E}/control/input.png">`,
  font: `<style>@font-face{font-family:cf;src:url(${E}/control/font.woff)}.cf{font-family:cf}</style><p class=cf>font</p>`,
  noscript: `<noscript><img src="${E}/control/noscript.png"></noscript>`,
  relative: `<img src="control-relative.png">`,
};
// Meta refresh navigates the frame, so it gets a page of its own.
const CONTROL_REFRESH = `<meta http-equiv="refresh" content="0;url=${E}/control/refresh">`;

const ORIGIN = "http://sanitizer-differential.test";
const DOC_PATH = "/__doc/";
const STUDIO_CSP = /<meta data-pandacode-policy [^>]*>/;
const RUST_CSP_PREFIX = /^<!doctype html><meta http-equiv="Content-Security-Policy" content="[^"]*">/;

/** "No URL" for the media-controls allowance: nothing that names a scheme, a protocol-relative or path reference. */
/** An emptied attribute (`poster=""`) or a `#fragment` reference is not a URL. */
const URL_ATTRIBUTE = /(?:^|[\s"'/])(?:src|href|xlink:href|srcset|imagesrcset|poster|data|background|action|formaction|ping|xml:base)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/gi;
const markupHasUrl = html => /[a-z][a-z0-9+.-]*:\/\/|\b(?:blob|data):|url\s*\(\s*["']?\s*[^\s"')#]|@import/i.test(html)
  || [...html.matchAll(URL_ATTRIBUTE)].some(([, a, b, c]) => { const value = (a ?? b ?? c).trim(); return value !== "" && !value.startsWith("#"); });

function studioDocuments(html, tokensCss) {
  const documents = {};
  try {
    const document = injectDesignSystem(html, tokensCss, "light");
    assert.match(document, STUDIO_CSP, "Studio's document carries its CSP meta");
    documents["studio-document"] = document.replace(STUDIO_CSP, "");
    for (const preview of ["light", "dark"])
      documents[`studio-preview-${preview}`] = applyPreviewColorScheme(document, preview).replace(STUDIO_CSP, "");
  } catch (error) {
    documents["studio-document"] = { refused: error.message };
  }
  try {
    documents["studio-sanitize"] = `<!doctype html>${sanitizeUntrustedHtmlString(html)}`;
  } catch (error) {
    documents["studio-sanitize"] = { refused: error.message };
  }
  return documents;
}

/** Build the native sanitizer into a scratch crate (as tests/design-bench.test.mjs does) and run every board. */
async function rustSanitize(t, boards) {
  const directory = await mkdtemp(join(tmpdir(), "panda-design-differential-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const native = new URL("../src-tauri/src/", import.meta.url);
  const screenshot = await readFile(new URL("design_screenshot/mod.rs", native), "utf8");
  const start = screenshot.indexOf("pub(crate) const PREVIEW_CSP");
  const end = screenshot.indexOf("fn is_valid_prefixed_shell_attr", start);
  assert.ok(start >= 0 && end > start, "native PREVIEW_CSP .. is_valid_prefixed_shell_attr span");
  const rustPath = file => JSON.stringify(fileURLToPath(new URL(file, native)));
  await Promise.all([
    // Seed the app lock: a fresh resolve could pick a version CI never fetched (a yanked serde broke --offline).
    copyFile(new URL("../src-tauri/Cargo.lock", import.meta.url), join(directory, "Cargo.lock")),
    writeFile(join(directory, "Cargo.toml"), `
[package]
name = "design-differential"
version = "0.0.0"
edition = "2021"
[[bin]]
name = "design-differential"
path = "main.rs"
[dependencies]
base64 = "0.22"
flate2 = "=1.1.10"
regex = "1"
serde_json = "1"
`),
    writeFile(join(directory, "main.rs"), `
#![allow(dead_code)]
mod screenshot {
    use base64::{engine::general_purpose::{STANDARD, STANDARD_NO_PAD}, Engine};
    use serde_json::{json, Value};
    type Result<T> = std::result::Result<T, String>;
    #[path = ${rustPath("design_screenshot/raster.rs")}]
    mod raster;
    #[path = ${rustPath("design_screenshot/sanitize/mod.rs")}]
    mod sanitize;
    use sanitize::{ForeignScan, tag_space};
    ${screenshot.slice(start, end)}

    pub fn evaluate(input: Value) -> Value {
        input.as_array().unwrap().iter().map(|html| {
            let html = html.as_str().unwrap();
            let height = artboard_height_meta(html).unwrap_or_else(|| first_screen_height(artboard_width(html, None).unwrap_or(1440)));
            match sanitize::sanitize_artboard_for_viewport(html, Some(height)) {
                Ok(document) => json!({ "html": document }),
                Err(error) => json!({ "refused": error }),
            }
        }).collect()
    }
}
fn main() {
    let input = serde_json::from_reader(std::fs::File::open("boards.json").unwrap()).unwrap();
    println!("{}", screenshot::evaluate(input));
}
`),
    writeFile(join(directory, "boards.json"), JSON.stringify(boards.map(board => board.html))),
  ]);
  const run = spawnSync("cargo", ["run", "--quiet", "--offline"], { cwd: directory, encoding: "utf8", timeout: 600_000, maxBuffer: 64 * 1024 * 1024 });
  if (!requireToolchain && (run.error?.code === "ENOENT" || /no matching package named|attempting to make an HTTP request, but --offline was specified/.test(run.stderr ?? ""))) {
    t.skip("Rust toolchain or cached crates unavailable");
    return null;
  }
  assert.ifError(run.error);
  assert.equal(run.status, 0, run.stderr);
  return JSON.parse(run.stdout).map(result => {
    if (result.refused !== undefined) return { refused: result.refused };
    assert.match(result.html, RUST_CSP_PREFIX, "native output starts with its CSP meta");
    return `<!doctype html>${result.html.replace(RUST_CSP_PREFIX, "")}`;
  });
}

const HEAVY_FILTER_MARKUP = /\b(?:blur|drop-shadow)\s*\(|<\s*(?:feGaussianBlur|feMorphology|feTurbulence|feConvolveMatrix)\b/i;

function sleep(ms) {
  return new Promise(resolve => setTimeout(resolve, ms));
}

async function boundedClose(close, timeoutMs = 5_000) {
  let timer;
  try {
    await Promise.race([
      Promise.resolve().then(close),
      new Promise(resolve => {
        timer = setTimeout(resolve, timeoutMs);
        timer.unref?.();
      }),
    ]);
  } catch {}
  finally { clearTimeout(timer); }
}

async function closeBrowserBounded(browser, timeoutMs = 10_000) {
  const proc = browser.process?.();
  let closed = false;
  let timer;
  try {
    await Promise.race([
      Promise.resolve().then(() => browser.close()).then(() => { closed = true; }),
      new Promise(resolve => {
        timer = setTimeout(resolve, timeoutMs);
        timer.unref?.();
      }),
    ]);
  } catch {}
  finally { clearTimeout(timer); }
  if (!closed && proc && proc.exitCode === null && proc.signalCode === null) {
    try { proc.kill("SIGKILL"); } catch {}
  }
}

async function launchEngine(t, engine) {
  const { chromium, webkit } = await import("@playwright/test");
  if (engine === "chrome") {
    if (!CHROME || !existsSync(CHROME)) {
      if (requireToolchain) assert.fail(`Chrome not found at ${CHROME ?? "<unresolved>"}`);
      t.diagnostic(`Chrome unavailable${CHROME ? ` at ${CHROME}` : ""}; set PANDACODE_TEST_CHROME`);
      return null;
    }
    return chromium.launch({
      executablePath: CHROME,
      chromiumSandbox: true,
      headless: true,
      args: [
        "--disable-gpu",
        "--disable-dev-shm-usage",
        "--disable-background-timer-throttling",
        "--disable-renderer-backgrounding",
        "--disable-backgrounding-occluded-windows",
      ],
    });
  }
  try {
    return await webkit.launch({ headless: true });
  } catch (error) {
    if (requireToolchain) throw error;
    t.diagnostic(`Playwright WebKit unavailable (${error.message.split("\n")[0]}); run npx playwright install webkit`);
    return null;
  }
}

/**
 * Load each document in its own navigation with every request intercepted (aborted unless it is the document
 * itself), and return the requests each document made. A request is attributed to the document through its
 * frame's URL, falling back to the page's current document for frames without one.
 */
async function loadAll(browser, documents, { concurrency = 4, settleMs = 200, recycleEvery = 25 } = {}) {
  const context = await browser.newContext({ javaScriptEnabled: false, serviceWorkers: "block", viewport: { width: 800, height: 600 } });
  const seen = new Map(documents.map(({ key }) => [key, []]));
  const byKey = new Map(documents.map(doc => [doc.key, doc.html]));
  const current = new WeakMap();
  const docKey = url => url.startsWith(ORIGIN + DOC_PATH) ? decodeURIComponent(url.slice((ORIGIN + DOC_PATH).length)) : null;
  const attribute = request => {
    let frame;
    try { frame = request.frame(); } catch { frame = null; }
    for (let cur = frame; cur; cur = cur.parentFrame()) {
      const key = docKey(cur.url());
      if (key !== null) return key;
    }
    return (frame && current.get(frame.page())) ?? "<unattributed>";
  };
  const record = request => {
    const url = request.url();
    if (docKey(url) !== null && request.isNavigationRequest() && byKey.has(docKey(url)) && !request.redirectedFrom()) return;
    const key = attribute(request);
    if (!seen.has(key)) seen.set(key, []);
    const list = seen.get(key);
    if (!list.includes(url)) list.push(url);
  };
  context.on("request", record);
  await context.route("**/*", route => {
    const request = route.request();
    const key = docKey(request.url());
    if (key !== null && byKey.has(key)) return route.fulfill({ status: 200, contentType: "text/html; charset=utf-8", body: byKey.get(key) });
    return route.abort("blockedbyclient");
  });
  const queue = [...documents], slow = [], retried = new Set();
  const workerCount = Math.min(concurrency, Math.max(1, documents.length));
  const openPage = async () => {
    const state = { page: await context.newPage(), crashed: false, loads: 0 };
    state.page.on("dialog", dialog => dialog.dismiss().catch(() => {}));
    state.page.on("crash", () => { state.crashed = true; });
    return state;
  };
  const closePage = async (state) => {
    if (!state) return;
    await boundedClose(() => state.page.close(), 5_000);
  };
  const worker = async () => {
    let state = await openPage();
    const recycle = async () => {
      await closePage(state);
      state = await openPage();
    };
    try {
      for (let doc = queue.shift(); doc; doc = queue.shift()) {
        if (state.crashed || state.page.isClosed()) await recycle();
        current.set(state.page, doc.key);
        const started = Date.now();
        let timedOut = false, failedCrash = false;
        try {
          await state.page.goto(ORIGIN + DOC_PATH + encodeURIComponent(doc.key), { waitUntil: "load", timeout: 10_000 });
        } catch (error) {
          // A refresh or aborted subresource may interrupt the load, and a costly render may hold it past the
          // deadline; neither is a leak. The requests made meanwhile are what count.
          if (error.name === "TimeoutError") timedOut = true;
          else if (/Page crashed|Cannot find web frame|Frame was detached|Target page, context or browser has been closed|Target closed/i.test(error.message)) failedCrash = true;
          else if (!/interrupted|aborted|ERR_ABORTED|cancelled|canceled|NS_BINDING_ABORTED|Navigation failed because page/i.test(error.message)) throw error;
        }
        const elapsed = Date.now() - started;
        await sleep(settleMs);
        state.loads++;
        // If a dirty/recycled page timed out or lost its frame, recycle and retry once on a clean page.
        if (((timedOut && state.loads > 1) || failedCrash) && !retried.has(doc.key)) {
          retried.add(doc.key);
          await recycle();
          queue.unshift(doc);
          continue;
        }
        if (timedOut) slow.push(doc.key);
        // Recycle after heavy filter/paint documents, timeouts, crashes, or periodic intervals so software raster
        // backing stores are released immediately instead of accumulating GBs across navigations.
        if (timedOut || failedCrash || state.crashed || elapsed >= 1_500 || HEAVY_FILTER_MARKUP.test(doc.html) || state.loads >= recycleEvery) {
          await recycle();
        }
      }
      // Let late requests land on this page's last document before the context goes away.
      await sleep(settleMs);
    } finally {
      await closePage(state);
    }
  };
  try {
    await Promise.all(Array.from({ length: workerCount }, worker));
  } finally {
    await boundedClose(() => context.close(), 10_000);
  }
  return Object.assign(seen, { slow });
}

function leaks(requests, markup) {
  return requests.filter(url => !url.startsWith("data:") && !(url.startsWith("blob:") && !markupHasUrl(markup)));
}

test("sanitized hostile artboards make no non-data: request in Chrome or WebKit (Studio and native Rust)", { skip: fullSkip, timeout: 1_200_000 }, async t => {
  const tokensCss = compileTokensCss(DEFAULT_TOKENS);
  if (BOARD_FILTER) t.diagnostic(`DESIGN_DIFFERENTIAL_FILTER=${BOARD_FILTER.source}: ${BOARDS.length} boards`);
  assert.ok(BOARDS.length > 0, "DESIGN_DIFFERENTIAL_FILTER matches no board");
  const rust = await rustSanitize(t, BOARDS);
  if (!rust) return;

  // Every board, through every sanitizer, CSP stripped.
  // Order by sanitizer (not by board) so identical heavy-paint boards do not pile onto all workers simultaneously.
  const bySanitizer = new Map();
  const refused = [];
  BOARDS.forEach((board, index) => {
    const variants = { ...studioDocuments(board.html, tokensCss), "rust-sanitize": rust[index] };
    for (const [sanitizer, html] of Object.entries(variants)) {
      if (typeof html !== "string") { refused.push(`${sanitizer} ${board.id}: ${html.refused}`); continue; }
      assert.doesNotMatch(html, /data-pandacode-policy/, `${sanitizer} ${board.id}: CSP meta stripped`);
      if (!bySanitizer.has(sanitizer)) bySanitizer.set(sanitizer, []);
      bySanitizer.get(sanitizer).push({ key: `${sanitizer}|${board.id}`, html });
    }
  });
  const documents = [...bySanitizer.values()].flat();

  // The control page: the same harness must see every unsanitized vector.
  const controlDocs = [
    { key: "control|vectors", html: `<!doctype html><body>${Object.values(CONTROL_VECTORS).join("\n")}</body>` },
    { key: "control|refresh", html: `<!doctype html>${CONTROL_REFRESH}<p>refresh</p>` },
  ];

  const found = [];
  let ranEngines = 0;
  for (const engine of ["chrome", "webkit"]) {
    const browser = await launchEngine(t, engine);
    if (!browser) continue;
    ranEngines++;
    try {
      const controls = await loadAll(browser, controlDocs, { concurrency: 2, settleMs: 1000 });
      const vectors = controls.get("control|vectors").concat(controls.get("control|refresh"));
      const missed = Object.keys(CONTROL_VECTORS).filter(name => {
        const path = name === "relative" ? "/control-relative.png" : `/control/${CONTROL_VECTORS[name].match(/\/control\/([\w.-]+)/)[1]}`;
        return !vectors.some(url => url.endsWith(path));
      });
      if (!vectors.some(url => url.endsWith("/control/refresh"))) missed.push("metaRefresh");
      t.diagnostic(`${engine} control: ${vectors.length} requests observed, missed [${missed.join(", ")}]`);
      assert.deepEqual(missed, [], `${engine}: the interceptor must observe every control vector`);

      const seen = await loadAll(browser, documents);
      for (const { key, html } of documents) {
        const bad = leaks(seen.get(key) ?? [], html);
        if (bad.length) found.push(`${engine} ${key}: ${bad.length} request(s), first ${bad[0]}\n  sanitized: ${html.slice(-400)}`);
      }
      for (const [key, urls] of seen) if (!documents.some(doc => doc.key === key) && urls.length)
        found.push(`${engine} ${key}: ${urls.join(" ")}`);
      t.diagnostic(`${engine}: ${documents.length} sanitized documents loaded; load event past 10 s (requests still checked): ${seen.slow.join(", ") || "none"}`);
    } finally {
      await closeBrowserBounded(browser);
    }
  }
  if (!ranEngines) { t.skip("neither Chrome nor WebKit is available"); return; }
  t.diagnostic(`${BOARDS.length} boards (${corpus.entries.length} corpus + ${EXTRA_BOARDS.length} extra) x 5 sanitizer outputs; ${refused.length} refused to render`);
  for (const line of refused) t.diagnostic(`refused: ${line}`);
  assert.deepEqual(found, [], `sanitized artboards made non-data: requests:\n${found.join("\n")}`);
});

test("the leak check allows engine blob: requests only for markup without a URL", () => {
  assert.deepEqual(leaks(["blob:http://x/1", "data:image/png;base64,AA"], "<video controls></video>"), []);
  assert.deepEqual(leaks(["blob:http://x/1"], `<video controls src="${PNG}"></video>`), ["blob:http://x/1"]);
  assert.deepEqual(leaks(["blob:http://x/1"], "<p style=\"background:url(x.png)\">x</p>"), ["blob:http://x/1"]);
  assert.deepEqual(leaks(["https://evil.example/a.png", "about:blank"], "<p>x</p>"), ["https://evil.example/a.png", "about:blank"]);
  assert.deepEqual(leaks(["blob:http://x/1"], '<video poster="" controls></video><svg><rect fill="url(#g)"/></svg>'), []);
  assert.deepEqual(leaks(["blob:http://x/1"], "<video poster=relative.png></video>"), ["blob:http://x/1"]);
  assert.equal(EXTRA_BOARDS.length, new Set(EXTRA_BOARDS.map(([id]) => id)).size, "unique extra board ids");
});
