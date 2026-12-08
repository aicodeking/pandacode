// The shared hostile-artboard corpus (tests/fixtures/design-sanitizer-corpus.json) asserted against
// Studio's sanitizer (src/design-tokens.ts), also as the benchmark reaches it (benchmarks/design-bench/audit.mjs
// re-exports Studio's module rather than porting it). The Rust screenshotter asserts the same file in
// src-tauri/src/design_screenshot/corpus_tests.rs. Each sanitizer must meet the shared expectations; byte-identical
// output is not required.
import test from "node:test";
import assert from "node:assert/strict";
import { readdir, readFile } from "node:fs/promises";
import { spawnSync } from "node:child_process";
import { hasHiddenText as benchmarkHidden, sanitizeUntrustedHtmlString as benchmarkSanitize } from "../benchmarks/design-bench/audit.mjs";

const fixture = JSON.parse(await readFile(new URL("./fixtures/design-sanitizer-corpus.json", import.meta.url), "utf8"));

/** The Rust screenshot sanitizer's source: `sanitize/mod.rs` and every split `sanitize/*.rs` module. */
async function readRustSanitizer() {
  const dir = new URL("../src-tauri/src/design_screenshot/sanitize/", import.meta.url);
  const files = (await readdir(dir)).filter(file => file.endsWith(".rs")).sort((a, b) => (b === "mod.rs") - (a === "mod.rs") || a.localeCompare(b));
  return (await Promise.all(files.map(file => readFile(new URL(file, dir), "utf8")))).join("\n");
}
const ALL_CHECKS = ["no-event-handlers", "no-external-urls", "no-blocked-elements", "filter-budget", "shadow-budget", "filter-params"];

const TAG = /<([A-Za-z][^\t\n\f\r />]*)((?:"[^"]*"|'[^']*'|[^'">])*)>/g;
const ATTR = /([^\t\n\f\r /"'>=][^\t\n\f\r />=]*)(?:[\t\n\f\r ]*=[\t\n\f\r ]*("[^"]*"|'[^']*'|[^\t\n\f\r >]*))?/g;
const STYLE_TEXT = /<style\b[^>]*>([\s\S]*?)(?:<\/style|$)/gi;
const CSS_EXTERNAL_LOADER = /@import|\b(?:url|image|image-set|-webkit-image-set|cross-fade|element|src)\(\s*["']?\s*(?:[a-z][a-z0-9+.-]*:|\/\/)/i;
const NAMED_REFS = { quot: '"', apos: "'", amp: "&", lt: "<", gt: ">" };

function decodeCharRefs(value) {
  return value.replace(/&(?:#[xX]([0-9a-fA-F]+)|#([0-9]+)|(quot|apos|amp|lt|gt));?/gi, (match, hex, dec, named) => {
    if (named) return NAMED_REFS[named.toLowerCase()];
    const code = hex ? parseInt(hex, 16) : Number(dec);
    return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : "�";
  });
}

function cssLoadsExternal(css) {
  // A comment separates tokens (`u/**/rl(` is not `url(`).
  const plain = css.replace(/\/\*[\s\S]*?(?:\*\/|$)/g, " ")
    .replace(/\\([0-9a-fA-F]{1,6})[\t\n\f\r ]?/g, (_, hex) => {
      const code = parseInt(hex, 16);
      return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : "";
    })
    .replaceAll("\\", "");
  return CSS_EXTERNAL_LOADER.test(plain);
}

const FILTER_DECLARATION = /(?:^|[{;}])[\t\n\f\r ]*(?:-webkit-)?(?:backdrop-)?filter[\t\n\f\r ]*:/gi;
const PLAIN_LENGTH = /^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?([a-zA-Z%]*)$/;
const uncomment = css => css.replace(/\/\*[\s\S]*?(?:\*\/|$)/g, "");

function closeParen(css, open) {
  let depth = 0;
  for (let i = open; i < css.length; i++) {
    if (css[i] === "(") depth++;
    else if (css[i] === ")" && --depth === 0) return i;
  }
  return css.length;
}

function components(args) {
  const parts = [];
  for (let i = 0, start = -1; i <= args.length; i++) {
    if (i === args.length || /[\t\n\f\r ]/.test(args[i])) { if (start >= 0) parts.push(args.slice(start, i)); start = -1; continue; }
    if (start < 0) start = i;
    if (args[i] === "(") i = closeParen(args, i);
  }
  return parts;
}

function radiusBounded(radius, max = fixture.filterBudget.maxBlurPx) {
  const plain = PLAIN_LENGTH.exec(radius);
  if (plain) return !plain[1] || (plain[1].toLowerCase() === "px" && Number(radius.slice(0, -2)) <= max);
  return /^min\(/i.test(radius) && radius.endsWith(`, ${max}px)`);
}

const SHADOW_DECLARATION = /(?:^|[{;}])[\t\n\f\r ]*((?:-webkit-)?box-shadow|text-shadow|--shadow[\w-]*)[\t\n\f\r ]*:([^;{}]*)/gi;
const OPAQUE = /^(?:var|env|attr|if)\(/i;

/** Every shadow declaration in one CSS context as `name:value` (comments read as nothing, mirrors `shadow_declarations`). */
function shadowDeclarations(css) {
  return [...uncomment(css).matchAll(SHADOW_DECLARATION)].map(([, name, value]) => `${name.toLowerCase()}:${value.trim()}`);
}

/** Every shadow declaration of a document: stylesheets first, then style attributes, in document order. */
function documentShadows(html) {
  const found = [];
  for (const [, css] of html.matchAll(STYLE_TEXT)) found.push(...shadowDeclarations(css));
  for (const [, , rawAttrs] of html.matchAll(TAG))
    for (const attr of attributes(rawAttrs)) if (attr.name.split(":").at(-1) === "style") found.push(...shadowDeclarations(attr.value));
  return found;
}

/** Shadow layers over the corpus's shadowBudget in one declaration (see the shadow-budget check). */
function shadowViolations(declaration) {
  const { maxLayers, maxSpreadPx } = fixture.shadowBudget;
  const colon = declaration.indexOf(":"), token = declaration.startsWith("--");
  const value = declaration.slice(colon + 1).replace(/!.*$/s, "");
  const layers = [];
  for (let i = 0, depth = 0, start = 0; i <= value.length; i++) {
    if (i === value.length || (value[i] === "," && depth === 0)) { layers.push(value.slice(start, i)); start = i + 1; }
    else if (value[i] === "(") depth++;
    else if (value[i] === ")") depth--;
  }
  const found = layers.length > maxLayers ? [`${layers.length} shadow layers in ${declaration}`] : [];
  for (const layer of layers) {
    const parts = components(layer), lengths = parts.filter(p => PLAIN_LENGTH.test(p) || /^(?:calc|min|max|clamp)\(/i.test(p));
    const opaque = parts.findIndex(p => OPAQUE.test(p));
    const bounded = lengths.length >= 3
      ? radiusBounded(lengths[2]) && (lengths.length < 4 || radiusBounded(lengths[3], maxSpreadPx))
        && (opaque < 0 || (opaque > parts.indexOf(lengths[2])
          && (declaration.startsWith("text-shadow:") || (lengths.length >= 4 && opaque > parts.indexOf(lengths[3])))))
      : opaque < 0 || (!token && layers.length === 1 && parts.length === 1 && /^var\([\t\n\f\r ]*--shadow[\w-]*[\t\n\f\r ]*\)$/i.test(parts[0]));
    if (!bounded) found.push(`shadow layer ${layer.trim()} in ${declaration}`);
  }
  return found;
}

/** Unbounded blur radii in one CSS context (see the corpus's filter-budget check). */
function radiusViolations(css) {
  const found = [];
  for (const match of uncomment(css).matchAll(/(?<![\w-])(blur|drop-shadow)\(/gi)) {
    const text = match.input, open = match.index + match[0].length - 1;
    const args = text.slice(open + 1, closeParen(text, open));
    if (match[1].toLowerCase() === "blur") {
      if (args.trim() && !radiusBounded(args.trim())) found.push(`blur(${args})`);
      continue;
    }
    const parts = components(args), lengths = parts.filter(p => PLAIN_LENGTH.test(p) || /^(?:calc|min|max|clamp)\(/i.test(p));
    if (lengths.length >= 3 ? !radiusBounded(lengths[2]) : parts.some(p => /^(?:var|env|attr|if)\(/i.test(p)))
      found.push(`drop-shadow(${args})`);
  }
  return found;
}

/** Kept filter declarations and SVG filter primitive start tags (mirrors `filter_counts` in corpus_tests.rs). */
function filterCounts(html) {
  let declarations = 0, primitives = 0;
  for (const [, rawName, rawAttrs] of html.matchAll(TAG)) {
    if (fixture.filterPrimitives.includes(rawName.toLowerCase())) primitives++;
    for (const attr of attributes(rawAttrs)) {
      const local = attr.name.split(":").at(-1);
      if (local === "style") declarations += [...uncomment(attr.value).matchAll(FILTER_DECLARATION)].length;
      else if (local === "filter" && attr.valued) declarations++;
    }
  }
  for (const [, css] of html.matchAll(STYLE_TEXT)) declarations += [...uncomment(css).matchAll(FILTER_DECLARATION)].length;
  return { declarations, primitives };
}

function attributes(raw) {
  return [...raw.matchAll(ATTR)].map(([, name, value]) => ({
    name: name.toLowerCase(),
    value: decodeCharRefs(/^["']/.test(value ?? "") ? value.slice(1, -1) : value ?? ""),
    valued: value !== undefined,
  }));
}

const PRIMITIVE_PARAMS = ["stddeviation", "radius", "scale", "numoctaves", "order", "kernelmatrix", "surfacescale", "kernelunitlength", "basefrequency"];
const FILTER_ELEMENT_PARAMS = ["x", "y", "width", "height", "primitiveunits"];
const SVG_NUMBER = /^[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?$/;
const REGION_LENGTH = /^[\t\n\f\r ]*([+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?)(%|px)?[\t\n\f\r ]*$/;
const svgList = value => value.split(/[\t\n\f\r ,]+/).filter(Boolean);

/** Every kept SVG filter parameter as `tag attr=value`, in document order (mirrors `filter_params` in corpus_tests.rs). */
function filterParams(html) {
  const found = [];
  for (const [, rawName, rawAttrs] of html.matchAll(TAG)) {
    const tag = rawName.toLowerCase();
    const names = tag === "filter" ? FILTER_ELEMENT_PARAMS : fixture.filterPrimitives.includes(tag) ? PRIMITIVE_PARAMS : [];
    for (const attr of attributes(rawAttrs)) if (attr.valued && names.includes(attr.name)) found.push(`${tag} ${attr.name}=${attr.value}`);
  }
  return found;
}

/** SVG filter parameters over the corpus's filterParamBudget (see the filter-params check). */
function filterParamViolations(html) {
  const budget = fixture.filterParamBudget, found = [];
  const caps = {
    stddeviation: [budget.FILTER_STD_DEVIATION_MAX, 2], radius: [budget.FILTER_MORPHOLOGY_RADIUS_MAX, 2],
    scale: [budget.FILTER_DISPLACEMENT_SCALE_MAX, 1], numoctaves: [budget.FILTER_NUM_OCTAVES_MAX, 1], order: [budget.FILTER_CONVOLVE_ORDER_MAX, 2],
    surfacescale: [budget.FILTER_SURFACE_SCALE_MAX, 1], basefrequency: [budget.FILTER_BASE_FREQUENCY_MAX, 2],
  };
  for (const [, rawName, rawAttrs] of html.matchAll(TAG)) {
    const tag = rawName.toLowerCase(), attrs = attributes(rawAttrs);
    // The parser keeps an attribute's first occurrence, valued or not.
    const first = name => attrs.find(attr => attr.name === name)?.value;
    for (const attr of attrs.filter(a => a.valued)) {
      const bad = () => found.push(`${tag} ${attr.name}=${attr.value}`);
      if (tag === "filter") {
        if (attr.name === "primitiveunits" && attr.value !== "userSpaceOnUse") bad();
        if (!["x", "y", "width", "height"].includes(attr.name)) continue;
        const length = REGION_LENGTH.exec(attr.value), n = Number(length?.[1]), size = attr.name === "width" || attr.name === "height";
        const percent = length?.[2] === "%" ? 1 : 100;
        const ok = length && (length[2] !== "%" && first("filterunits") === "userSpaceOnUse"
          ? Math.abs(n) <= budget.FILTER_REGION_MAX_USER_SPACE
          : length[2] !== "px" && (size ? n <= budget.FILTER_REGION_MAX_PERCENT / percent : n >= budget.FILTER_REGION_MIN_PERCENT / percent));
        if (!ok) bad();
        continue;
      }
      if (!fixture.filterPrimitives.includes(tag)) continue;
      const numbers = svgList(attr.value), valid = numbers.length > 0 && numbers.every(n => SVG_NUMBER.test(n));
      if (attr.name === "kernelunitlength") bad();
      else if (attr.name === "kernelmatrix") {
        const [x, y = x] = svgList(first("order") ?? "3").map(Number);
        if (!valid || numbers.length !== x * y) bad();
      } else if (caps[attr.name]) {
        const [max, most] = caps[attr.name];
        if (!valid || numbers.length > most || numbers.some(n => Math.abs(Number(n)) > max)) bad();
      }
    }
  }
  return found;
}

/** Every broken expectation of `checks` in sanitized `html` (mirrors `violations` in corpus_tests.rs). */
function violations(html, checks = ALL_CHECKS) {
  const found = [];
  for (const [, rawName, rawAttrs] of html.matchAll(TAG)) {
    const name = rawName.toLowerCase();
    const attrs = attributes(rawAttrs);
    if (checks.includes("no-blocked-elements")
      && (fixture.blockedElements.includes(name) || (name === "meta" && attrs.some(a => a.name === "http-equiv"))))
      found.push(`blocked <${name}>`);
    for (const attr of attrs) {
      const local = attr.name.split(":").at(-1);
      if (checks.includes("no-event-handlers") && /^on[a-z]/.test(local)) found.push(`handler ${attr.name}`);
      if (!checks.includes("no-external-urls")) continue;
      const value = attr.value.trim();
      const css = fixture.cssAttributes.includes(local);
      if ((attr.name === "xml:base" && value !== "") || (css && cssLoadsExternal(value))) found.push(`url ${attr.name}=${value}`);
      else if (fixture.urlAttributes.includes(local) && !(value === "" || value.startsWith("#")
        || value.toLowerCase().startsWith("data:image/") || (css && !value.includes(":") && !value.includes("//"))))
        found.push(`url ${attr.name}=${value}`);
    }
  }
  if (checks.includes("no-external-urls"))
    for (const [, css] of html.matchAll(STYLE_TEXT))
      if (cssLoadsExternal(css)) found.push(`css loader in ${css}`);
  if (checks.includes("filter-budget")) {
    const { declarations, primitives } = filterCounts(html);
    if (declarations > fixture.filterBudget.declarations) found.push(`${declarations} filter declarations`);
    if (primitives > fixture.filterBudget.primitives) found.push(`${primitives} filter primitives`);
    for (const [, css] of html.matchAll(STYLE_TEXT)) found.push(...radiusViolations(css));
    for (const [, , rawAttrs] of html.matchAll(TAG))
      for (const attr of attributes(rawAttrs))
        if (fixture.cssAttributes.includes(attr.name.split(":").at(-1))) found.push(...radiusViolations(attr.value));
  }
  if (checks.includes("shadow-budget")) for (const declaration of documentShadows(html)) found.push(...shadowViolations(declaration));
  if (checks.includes("filter-params")) found.push(...filterParamViolations(html));
  return found;
}

function studioOutputs() {
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", "--input-type=module", "-e", `
    import { sanitizeUntrustedHtmlString } from './src/design-tokens.ts';
    let input = ''; for await (const chunk of process.stdin) input += chunk;
    process.stdout.write(JSON.stringify(JSON.parse(input).map(html => sanitizeUntrustedHtmlString(html))));
  `], { encoding: "utf8", input: JSON.stringify(fixture.entries.map(e => e.html)), cwd: new URL("..", import.meta.url), timeout: 30_000 });
  assert.equal(run.status, 0, run.stderr);
  return JSON.parse(run.stdout);
}

test("the shared sanitizer corpus is well formed and covers every category", () => {
  assert.ok(fixture.entries.length >= 60, `${fixture.entries.length} entries`);
  assert.equal(new Set(fixture.entries.map(e => e.id)).size, fixture.entries.length, "entry ids are unique");
  for (const entry of fixture.entries) {
    assert.ok(entry.expect.length > 0 && entry.expect.every(check => ALL_CHECKS.includes(check)), entry.id);
    assert.equal(typeof entry.html, "string", entry.id);
  }
  const categories = new Set(fixture.entries.map(e => e.category));
  for (const category of ["url-attr", "srcset", "base", "meta", "form", "blocked", "svg-animation", "attr-parsing", "css", "indirection", "foreign", "filter", "filter-params", "color-scheme-rewrite"])
    assert.ok(categories.has(category), `missing ${category}`);
  const html = fixture.entries.map(e => e.html).join("\n");
  for (const needle of ["attr(", "var(", "<style/>", "<style />", "srcset", "<base", "refresh", "action=", "<animate", "<set", "\\75", "<math", "<xmp",
    "backdrop-filter", "drop-shadow(", "<feGaussianBlur", "fil\\74 er", "filter/**/:", "text-shadow", "-webkit-box-shadow", "var(--shadow",
    "<feMorphology", "numOctaves", "kernelMatrix", "kernelUnitLength", "filterUnits=\"userSpaceOnUse\"", "primitiveUnits",
    "<style-x>", "<stylex>", "(prefers-color-scheme/*</svg>*/:dark)", "(prefers-color-scheme/*</svg>*/:light)", "</math>*/",
    "</svg data-pandacode-tokens>", "</math data-pandacode-policy>", "</foreignObject data-pandacode-viewport>", "</SVG DATA-PANDACODE-TOKENS>"])
    assert.ok(html.includes(needle), `corpus lacks ${needle}`);
  for (const entry of fixture.entries.filter(e => e.expect.includes("filter-budget"))) {
    const counts = entry.filterCounts;
    assert.ok(Number.isInteger(counts?.declarations) && Number.isInteger(counts?.primitives), `${entry.id} lacks filterCounts`);
  }
  for (const entry of fixture.entries.filter(e => e.expect.includes("shadow-budget")))
    assert.ok(Array.isArray(entry.shadowValues) && entry.shadowValues.every(v => typeof v === "string"), `${entry.id} lacks shadowValues`);
  for (const entry of fixture.entries.filter(e => e.expect.includes("filter-params")))
    assert.ok(Array.isArray(entry.filterParams) && entry.filterParams.every(v => typeof v === "string"), `${entry.id} lacks filterParams`);
});

test("the corpus lists match the Rust screenshotter's URL, CSS and blocked-element sets", async () => {
  const rust = await readRustSanitizer();
  const list = re => [...rust.match(re)[1].matchAll(/"([^"]+)"/g)].map(([, name]) => name);
  const rustUrl = list(/pub\(super\) const URL_ATTRS: &\[&str\] = &\[([^\]]*)\]/).filter(name => name !== "xml:base");
  assert.deepEqual([...rustUrl].sort(), [...fixture.urlAttributes].sort());
  assert.deepEqual(list(/const CSS_PRESENTATION_ATTRS: &\[&str\] = &\[([^\]]*)\]/).sort(),
    fixture.cssAttributes.filter(name => name !== "style").sort());
  const blockedArm = rust.match(/let blocked = blocked_raw\.is_some\(\)\s*\|\| matches!\(\s*name\.as_str\(\),([^)]*)\)/)[1];
  const rustBlocked = [...blockedArm.matchAll(/"([^"]+)"/g)].map(([, name]) => name).filter(name => name !== "meta");
  for (const name of rustBlocked) assert.ok(fixture.blockedElements.includes(name), `fixture lacks Rust-blocked ${name}`);
});

test("the corpus filter lists and budget match all three sanitizers", async () => {
  const studio = await import("../src/design-tokens.ts").catch(() => null);
  const benchmark = await import("../benchmarks/design-bench/audit.mjs");
  const rust = await readRustSanitizer();
  const rustList = name => [...rust.match(new RegExp(`const ${name}: &\\[&str\\] = &\\[([^\\]]*)\\]`))[1].matchAll(/"([^"]+)"/g)].map(([, v]) => v);
  const rustNumber = name => Number(rust.match(new RegExp(`const ${name}: (?:usize|f64) = (-?[0-9.]+);`))[1]);
  assert.deepEqual(rustList("FILTER_PRIMITIVES").sort(), [...fixture.filterPrimitives].sort());
  assert.deepEqual({ maxBlurPx: rustNumber("FILTER_BLUR_MAX_PX"), declarations: rustNumber("MAX_FILTER_DECLARATIONS"), primitives: rustNumber("MAX_FILTER_PRIMITIVES") },
    fixture.filterBudget);
  assert.deepEqual({ maxLayers: rustNumber("MAX_SHADOW_LAYERS"), maxSpreadPx: rustNumber("SHADOW_SPREAD_MAX_PX") }, fixture.shadowBudget);
  for (const module of [benchmark, studio].filter(Boolean)) {
    assert.deepEqual({ maxLayers: module.MAX_SHADOW_LAYERS, maxSpreadPx: module.SHADOW_SPREAD_MAX_PX }, fixture.shadowBudget);
    assert.deepEqual([...module.FILTER_PRIMITIVES].sort(), [...fixture.filterPrimitives].sort());
    assert.deepEqual({ maxBlurPx: module.FILTER_BLUR_MAX_PX, declarations: module.MAX_FILTER_DECLARATIONS, primitives: module.MAX_FILTER_PRIMITIVES },
      fixture.filterBudget);
  }
  // Parity: the SVG filter parameter and region caps are the same constants in all three sanitizers.
  const names = Object.keys(fixture.filterParamBudget);
  assert.equal(names.length, 10);
  const pick = read => Object.fromEntries(names.map(name => [name, read(name)]));
  assert.deepEqual(pick(rustNumber), fixture.filterParamBudget, "Rust sanitize/");
  assert.deepEqual(pick(name => benchmark[name]), fixture.filterParamBudget, "benchmark audit.mjs");
  if (studio) assert.deepEqual(pick(name => studio[name]), fixture.filterParamBudget, "Studio design-tokens.ts");
});

test("the corpus checker flags unsanitized payloads and passes clean markup", () => {
  for (const html of [
    '<img src=x onerror="a()">', '<img src="https://evil.example/a.png">', '<svg xml:base="https://evil.example/"></svg>',
    '<style>p{background:\\75rl(//evil.example/a)}</style>', '<p style="background:url(&quot;https://evil.example/a&quot;)">x</p>',
    '<style>@import "x.css";</style>', '<meta http-equiv="refresh" content="0">', '<SCRIPT>a()</SCRIPT>',
    '<p style="filter:blur(25px)">x</p>', '<svg><rect filter="drop-shadow(0 0 1em red)"/></svg>', '<style>a{filter:drop-shadow(var(--s))}</style>',
    '<i style="filter:none"></i>'.repeat(33), `<svg><filter>${'<feFlood/>'.repeat(17)}</filter></svg>`,
    '<p style="text-shadow:0 0 25px red">x</p>', '<style>a{box-shadow:0 0 2px 65px red}</style>', '<style>a{box-shadow:var(--s)}</style>',
    '<style>a{box-shadow:0 0 var(--r) red}</style>', '<style>a{--shadow-a:var(--shadow-b)}</style>', `<style>a{box-shadow:${Array(5).fill("0 1px red").join(",")}}</style>`,
    '<style>a{box-shadow:var(--shadow-md), var(--shadow-md)}</style>', '<style>a{text-shadow:0 0 2px red, var(--shadow-md) !important}</style>',
    '<svg><filter><feMorphology radius="9"/></filter></svg>', '<svg><filter><FEGAUSSIANBLUR stdDeviation="1 25"/></filter></svg>',
    '<svg><filter><feTurbulence numOctaves="5"/></filter></svg>', '<svg><filter><feConvolveMatrix order="3" kernelMatrix="1 1"/></filter></svg>',
    '<svg><filter><feDisplacementMap scale="-51"/></filter></svg>', '<svg><filter><feDiffuseLighting surfaceScale="-11"/></filter></svg>',
    '<svg><filter><feTurbulence baseFrequency="-.5 -2" numOctaves="-5"/></filter></svg>',
    '<svg><filter><feDiffuseLighting kernelUnitLength="1"/></filter></svg>', '<svg><filter><feGaussianBlur stdDeviation="1px"/></filter></svg>',
    '<svg><filter width="201%"></filter></svg>', '<svg><filter x="-0.6"></filter></svg>', '<svg><filter width="10px"></filter></svg>',
    '<svg><filter filterUnits="userSpaceOnUse" width="4097"></filter></svg>', '<svg><filter primitiveUnits="objectBoundingBox"></filter></svg>',
  ]) assert.notDeepEqual(violations(html), [], html);
  for (const html of [
    '<a href="#ok">x</a><svg><rect fill="url(#g)"/></svg>',
    '<p data-u="https://evil.example/a">x</p><style>p{color:red}</style>',
    '<img src="data:image/png;base64,AAAA">',
    '<style>a{filter:blur(24px) drop-shadow(0 300px 2px red) drop-shadow(0 0 min(2em, 24px) var(--c)) blur()}</style>',
    '<i style="filter:none"></i>'.repeat(32), `<svg><filter>${'<feFlood/>'.repeat(16)}</filter></svg>`,
    '<p style="text-shadow:0 0 24px red, 1px 1px 2px var(--c)">x</p>', '<style>a{box-shadow:inset 0 0 min(2em, 24px) min(9em, 64px) var(--c);--shadow-md:none}b{box-shadow:var(--shadow-md) !important}</style>',
    `<style>a{box-shadow:${Array(4).fill("0 1px red").join(",")} !important}</style>`,
    '<svg><filter x="-50%" width="200%" height="2"><feMorphology radius="3 2"/><feTurbulence baseFrequency="1 .5" numOctaves="4"/></filter></svg>',
    '<svg><filter><feDisplacementMap scale="-50"/><feSpecularLighting surfaceScale="-10"/><feTurbulence baseFrequency="-1 .5"/></filter></svg>',
    '<svg><filter filterUnits="userSpaceOnUse" x="-4096" width="4096px"><feConvolveMatrix order="2" kernelMatrix="1,0 0,1"/></filter></svg>',
  ]) assert.deepEqual(violations(html), [], html);
  // Unsanitized, the corpus must trip the checker, or the sanitizers are not being tested.
  const raw = fixture.entries.filter(entry => violations(entry.html, entry.expect).length > 0);
  assert.ok(raw.length >= fixture.entries.length * 0.8, `only ${raw.length} raw payloads trip the checker`);
  // Every filter entry is over budget before sanitizing.
  for (const entry of fixture.entries.filter(e => e.category === "filter"))
    assert.notDeepEqual(violations(entry.html, ["filter-budget"]), [], entry.id);
  for (const entry of fixture.entries.filter(e => e.category === "shadow"))
    assert.notDeepEqual(violations(entry.html, ["shadow-budget"]), [], entry.id);
  for (const entry of fixture.entries.filter(e => e.category === "filter-params"))
    assert.notDeepEqual(violations(entry.html, ["filter-params"]), [], entry.id);
});

test("Studio and benchmark sanitizers meet every shared corpus expectation", () => {
  const studio = studioOutputs();
  const failures = [];
  fixture.entries.forEach((entry, index) => {
    for (const [sanitizer, output] of [["Studio", studio[index]], ["benchmark", benchmarkSanitize(entry.html)]]) {
      const broken = violations(output, entry.expect);
      // Parity: every sanitizer keeps exactly the corpus's filter declaration and primitive counts.
      if (entry.filterCounts) {
        const counts = filterCounts(output);
        if (counts.declarations !== entry.filterCounts.declarations || counts.primitives !== entry.filterCounts.primitives)
          broken.push(`filter counts ${JSON.stringify(counts)}, expected ${JSON.stringify(entry.filterCounts)}`);
      }
      // Parity: every sanitizer budgets each shadow declaration to exactly the corpus's value.
      if (entry.shadowValues) {
        const shadows = documentShadows(output);
        if (JSON.stringify(shadows) !== JSON.stringify(entry.shadowValues))
          broken.push(`shadows ${JSON.stringify(shadows)}, expected ${JSON.stringify(entry.shadowValues)}`);
      }
      // Parity: every sanitizer keeps exactly the corpus's SVG filter parameters.
      if (entry.filterParams) {
        const params = filterParams(output);
        if (JSON.stringify(params) !== JSON.stringify(entry.filterParams))
          broken.push(`filter params ${JSON.stringify(params)}, expected ${JSON.stringify(entry.filterParams)}`);
      }
      if (broken.length) failures.push(`${sanitizer} ${entry.id}: ${broken.join("; ")}\n  in:  ${entry.html}\n  out: ${output}`);
    }
  });
  assert.deepEqual(failures, []);
});

// The shared hidden-text cases (Rust asserts the same list in src-tauri/src/design/tests/recovery_worktrees.rs).
test("Studio and benchmark hidden-text filters meet every shared corpus case", () => {
  assert.ok(fixture.hiddenText.length >= 20, `${fixture.hiddenText.length} hidden-text cases`);
  assert.equal(new Set(fixture.hiddenText.map(c => c.id)).size, fixture.hiddenText.length, "hidden-text ids are unique");
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", "--input-type=module", "-e", `
    import { hasHiddenText } from './src/design-studio-types.ts';
    const values = JSON.parse(process.argv[1]);
    console.log(JSON.stringify(values.map(value => [hasHiddenText(value, false), hasHiddenText(value, true)])));
  `, JSON.stringify(fixture.hiddenText.map(c => c.value))], { encoding: "utf8", cwd: new URL("..", import.meta.url), timeout: 30_000 });
  assert.equal(run.status, 0, run.stderr);
  const studio = JSON.parse(run.stdout);
  const failures = [];
  fixture.hiddenText.forEach((entry, index) => {
    const expected = [entry.hidden, entry.hiddenMultiline ?? entry.hidden];
    const bench = [benchmarkHidden(entry.value, false), benchmarkHidden(entry.value, true)];
    for (const [label, got] of [["Studio", studio[index]], ["benchmark", bench]])
      if (JSON.stringify(got) !== JSON.stringify(expected)) failures.push(`${label} ${entry.id}: ${JSON.stringify(got)}, expected ${JSON.stringify(expected)}`);
  });
  assert.deepEqual(failures, []);
});

// Studio regex-edits style bodies after sanitizing (applyPreviewColorScheme → rewriteStyleTags in
// src/design-board-theme.ts): the whole corpus, injected through injectDesignSystem and then rewritten for either
// preview theme, must still hold no external loader, event handler or blocked element. Each entry also runs beside
// an author `prefers-color-scheme` block, so the rewrite path always fires.
test("N1 preview color-scheme rewrites keep every corpus entry sanitized", () => {
  const SCHEME = "<style>@media (prefers-color-scheme: dark){body{color:#fff}}</style>";
  const inputs = fixture.entries.flatMap(entry => [entry.html, SCHEME + entry.html, entry.html + SCHEME]);
  const run = spawnSync(process.execPath, ["--experimental-strip-types", "--no-warnings", "--input-type=module", "-e", `
    import { compileTokensCss, DEFAULT_TOKENS, injectDesignSystem } from './src/design-tokens.ts';
    import { applyPreviewColorScheme } from './src/design-board-theme.ts';
    let input = ''; for await (const chunk of process.stdin) input += chunk;
    const tokens = compileTokensCss(DEFAULT_TOKENS);
    process.stdout.write(JSON.stringify(JSON.parse(input).map(html => ['light', 'dark'].flatMap(base => {
      const injected = injectDesignSystem(html, tokens, base);
      return [injected, applyPreviewColorScheme(injected, 'light'), applyPreviewColorScheme(injected, 'dark')];
    }))));
  `], { encoding: "utf8", input: JSON.stringify(inputs), cwd: new URL("..", import.meta.url), timeout: 60_000, maxBuffer: 256 * 1024 * 1024 });
  assert.equal(run.status, 0, run.stderr);
  const outputs = JSON.parse(run.stdout);
  // Studio's own leading CSP meta (`data-pandacode-policy`) is the one http-equiv meta allowed.
  const ownPolicy = /<meta data-pandacode-policy http-equiv="Content-Security-Policy" content="[^"]*">/;
  // The rewrite runs on sanitized markup and may add only its own color-scheme meta: every start and end tag and
  // every markup-significant character (`<>&"'`) must survive it in place, or a deleted `</svg>` (a CSS comment in a
  // `<style-x>` "body") can move a later `<style>` into foreign content, where `&#117;rl(` decodes to `url(`.
  const schemeMeta = /<meta data-pandacode-color-scheme name="color-scheme" content="(?:light|dark)">/;
  const skeleton = output => {
    const html = output.replace(schemeMeta, "");
    return { tags: [...html.matchAll(/<\/?[A-Za-z][^\t\n\f\r />]*/g)].map(([tag]) => tag.toLowerCase()).join(" "), marks: html.replace(/[^<>&"']/g, "") };
  };
  const checks = ["no-event-handlers", "no-external-urls", "no-blocked-elements"];
  const failures = [];
  inputs.forEach((html, index) => {
    const entry = fixture.entries[Math.floor(index / 3)], wanted = checks.filter(check => entry.expect.includes(check));
    outputs[index].forEach((output, step) => {
      assert.match(output, ownPolicy, `${entry.id}: Studio's policy meta leads the document`);
      const broken = violations(output.replace(ownPolicy, ""), wanted);
      if (step % 3 !== 0) {
        const injected = skeleton(outputs[index][step - (step % 3)]), rewritten = skeleton(output);
        if (rewritten.tags !== injected.tags) broken.push(`tags changed:\n    ${injected.tags}\n    ${rewritten.tags}`);
        else if (rewritten.marks !== injected.marks) broken.push("markup-significant characters changed");
      }
      if (broken.length) failures.push(`${entry.id} variant ${index % 3} step ${step}: ${broken.join("; ")}\n  in:  ${html}`);
    });
  });
  assert.deepEqual(failures, []);
});

test("closing-tag and start-tag reserved marker attributes never drop foreign tags or desync foreign tracking", () => {
  const studio = studioOutputs();
  const markerIds = [
    ["closing-svg-marker-tokens", ["<svg>", "</svg>"]],
    ["closing-math-marker-policy", ["<math>", "</math>"]],
    ["closing-foreignobject-marker-viewport", ["<svg>", "<foreignobject>", "</foreignobject>", "</svg>"]],
    ["closing-svg-marker-uppercase", ["<svg>", "</svg>"]],
    ["closing-svg-marker-with-other-attrs", ["<svg>", "</svg>"]],
    ["opening-svg-marker-tokens", ["<svg>", "</svg>"]],
    ["closing-math-marker-uppercase-attrs", ["<math>", "</math>"]],
  ];
  for (const [id, requiredTags] of markerIds) {
    const index = fixture.entries.findIndex(e => e.id === id);
    assert.ok(index >= 0, `missing corpus entry ${id}`);
    const entry = fixture.entries[index];
    for (const [sanitizer, output] of [["Studio", studio[index]], ["benchmark", benchmarkSanitize(entry.html)]]) {
      assert.doesNotMatch(output, /<\/[a-z][^\t\n\f\r />]*\s+[^>]*>/i, `${sanitizer} ${id}: end tag kept attributes: ${output}`);
      assert.doesNotMatch(output, /data-pandacode-/i, `${sanitizer} ${id}: author reserved marker survived: ${output}`);
      let cursor = 0;
      for (const tag of requiredTags) {
        const at = output.toLowerCase().indexOf(tag, cursor);
        assert.ok(at >= 0, `${sanitizer} ${id}: expected ${tag} in ${output}`);
        cursor = at + tag.length;
      }
      if (id === "opening-svg-marker-tokens") {
        assert.doesNotMatch(output, /<style/i, `${sanitizer} ${id}: foreign <style> with entity reference must be dropped: ${output}`);
      }
    }
  }
});
