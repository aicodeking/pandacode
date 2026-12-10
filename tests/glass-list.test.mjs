// Glass list guard. While a stream is on screen (html[data-streaming]) or the sky has judged paint costly
// (html[data-costly-paint]), src/motion.css drops the backdrop blur from a hand-written list of glass surfaces rather
// than from `*` (a universal rule restyles the whole document when a run starts and ends). This test keeps that list
// complete and opaque: every src/**/*.css rule that sets `backdrop-filter` or `-webkit-backdrop-filter` to anything but
// `none` must be covered by a selector in the motion.css rule that sets both back to `none` under
// `html:is([data-costly-paint],[data-streaming])`, and every non-scrim selector in that rule must also get a solid fill
// fallback under the same prefix.
//
// Matching is structural and deliberately simple (limits):
// - Comments are stripped; @media/@supports/@layer/@container/@scope bodies are read as plain rules (the condition is
//   ignored), @keyframes/@font-face/@property/@page bodies are skipped. Nested rules join their parent with a
//   descendant combinator, or replace `&` when present.
// - `:is()`/`:where()` lists are expanded into alternatives; `:not()`, `:has()` and other pseudo-classes are dropped
//   from the glass selector, which only broadens it (so coverage of the broader selector is coverage of the rule).
// - A cover selector C covers a glass selector S when C's subject (last compound) asks for a subset of S's subject's
//   type, classes, ids, attributes and pseudo-element (pseudo-elements must be equal), and every class, id, type and
//   attribute in C's ancestor compounds appears somewhere in S's ancestor compounds. Combinator kinds (`>` vs
//   descendant) and ancestor order are not compared.
// - A `var()` value counts as glass (it may resolve to a blur). Values in a Shadow DOM sheet are scanned too: a
//   document selector cannot reach them, so such a sheet would need an explicit exemption here (none today).
// - SEPARATE_WINDOWS lists sheets that only style their own webview document (the launcher, the menu bar popover),
//   where nothing sets data-streaming or data-costly-paint (both come from sky-window.ts and scenes/page-state.ts in
//   the main window). The test checks that each entry module does not import those directly; transitive imports are
//   not followed.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { join, relative } from 'node:path';

const ROOT = new URL('..', import.meta.url).pathname;
const SRC = join(ROOT, 'src');
const MOTION = join(SRC, 'motion.css');
const COVER_PREFIX = 'html:is([data-costly-paint],[data-streaming])';
const BACKDROP = new Set(['backdrop-filter', '-webkit-backdrop-filter']);
const SKIP_AT = /^@(keyframes|-webkit-keyframes|font-face|property|page|counter-style|font-feature-values)\b/i;
const SEPARATE_WINDOWS = {
  'src/overlay.css': 'src/overlay.ts',
  'src/overlay-model-picker.css': 'src/overlay.ts',
  'src/tray-popover.css': 'src/tray-popover.ts',
};
const PAGE_STATE_IMPORT = /from\s+['"]\.\/(sky-window|scenes\/page-state)['"]|import\(\s*['"]\.\/(sky-window|scenes\/page-state)['"]/;
const NOT_GLASS = new Set(['none', 'initial', 'inherit', 'unset', 'revert', 'revert-layer']);
const FLAT_PREFIX = /^(?::where\()?html:is\(\[data-costly-paint\],\[data-streaming\]\)\)?(?:\[data-theme\]|:root)* /;
/** Modal backdrops dim the workspace behind a dialog rather than painting an opaque card. */
export const SCRIM_SURFACES = new Set(['.dialog-scrim', 'dialog::backdrop']);
/** Tokens whose main-window definitions are translucent outside @media(prefers-reduced-transparency:reduce). */
const TRANSLUCENT_TOKENS = /--(?:glass-|dock-fill\b|workspace-frost|sky-glass\b|thread-surface\b|scrim\b|ds-(?:card|raised|fill|track|row-))/;

const stripComments = css => css.replace(/\/\*[\s\S]*?\*\//g, '');

/** Splits on `sep` at depth 0 (outside (), [] and strings). */
function splitTop(text, sep) {
  const parts = [];
  let depth = 0, quote = '', start = 0;
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (quote) { if (ch === '\\') i++; else if (ch === quote) quote = ''; continue; }
    if (ch === '"' || ch === "'") quote = ch;
    else if (ch === '(' || ch === '[') depth++;
    else if (ch === ')' || ch === ']') depth--;
    else if (ch === sep && depth === 0) { parts.push(text.slice(start, i)); start = i + 1; }
  }
  parts.push(text.slice(start));
  return parts.map(part => part.trim()).filter(Boolean);
}

/** Index of the brace closing the one at `open`. */
function closingBrace(css, open) {
  let depth = 0, quote = '';
  for (let i = open; i < css.length; i++) {
    const ch = css[i];
    if (quote) { if (ch === '\\') i++; else if (ch === quote) quote = ''; continue; }
    if (ch === '"' || ch === "'") quote = ch;
    else if (ch === '{') depth++;
    else if (ch === '}' && --depth === 0) return i;
  }
  throw new Error('unbalanced braces');
}

function joinNested(parents, child) {
  if (!parents.length) return [child];
  return parents.map(parent => child.includes('&') ? child.replaceAll('&', `:is(${parent})`) : `${parent} ${child}`);
}

/** Every style rule as { selectors, declarations: [{ property, value }] }, nesting resolved. */
export function parseRules(css, parents = []) {
  const rules = [];
  const body = stripComments(css);
  let i = 0, declStart = 0;
  const declarations = [];
  const takeDeclarations = text => {
    for (const decl of splitTop(text, ';')) {
      const colon = decl.indexOf(':');
      if (colon > 0) declarations.push({ property: decl.slice(0, colon).trim().toLowerCase(), value: decl.slice(colon + 1).trim() });
    }
  };
  while (i < body.length) {
    const open = body.indexOf('{', i);
    if (open < 0) break;
    // The prelude starts after the last `;` or `}` before the brace.
    const before = body.slice(declStart, open);
    const cut = Math.max(before.lastIndexOf(';'), before.lastIndexOf('}'));
    takeDeclarations(before.slice(0, cut + 1));
    const prelude = before.slice(cut + 1).trim();
    const close = closingBrace(body, open);
    const inner = body.slice(open + 1, close);
    if (prelude.startsWith('@')) {
      if (!SKIP_AT.test(prelude)) rules.push(...parseRules(inner, parents));
    } else {
      const selectors = splitTop(prelude, ',').flatMap(child => joinNested(parents, child));
      rules.push(...parseRules(inner, selectors));
    }
    i = declStart = close + 1;
  }
  takeDeclarations(body.slice(declStart));
  if (parents.length && declarations.length) rules.unshift({ selectors: parents, declarations });
  return rules;
}

const isGlass = declaration => BACKDROP.has(declaration.property)
  && !NOT_GLASS.has(declaration.value.replace(/!important$/i, '').trim().toLowerCase());
const isCleared = declaration => BACKDROP.has(declaration.property) && /^none\b/i.test(declaration.value);

/** Expands the first `:is()`/`:where()` list into alternatives, recursively (bounded by the selector's lists). */
function expandIs(selector) {
  const match = /:(is|where)\(/i.exec(selector);
  if (!match) return [selector];
  const open = match.index + match[0].length - 1;
  let depth = 0, close = open;
  for (; close < selector.length; close++) {
    if (selector[close] === '(') depth++;
    else if (selector[close] === ')' && --depth === 0) break;
  }
  const head = selector.slice(0, match.index), tail = selector.slice(close + 1);
  return splitTop(selector.slice(open + 1, close), ',').flatMap(item => expandIs(`${head}${item}${tail}`));
}

/** Drops pseudo-classes (keeping pseudo-elements), including their argument lists. */
function dropPseudoClasses(compound) {
  let out = '';
  for (let i = 0; i < compound.length; i++) {
    if (compound[i] === ':' && compound[i + 1] !== ':' && compound[i - 1] !== ':') {
      let j = i + 1;
      while (j < compound.length && /[\w-]/.test(compound[j])) j++;
      if (compound[j] === '(') {
        let depth = 0;
        for (; j < compound.length; j++) {
          if (compound[j] === '(') depth++;
          else if (compound[j] === ')' && --depth === 0) { j++; break; }
        }
      }
      i = j - 1;
      continue;
    }
    out += compound[i];
  }
  return out;
}

/** Compounds of a selector, split at top-level combinators. */
function compounds(selector) {
  const result = [];
  let depth = 0, current = '';
  for (const ch of selector.trim()) {
    if (ch === '(' || ch === '[') depth++;
    if (ch === ')' || ch === ']') depth--;
    if (depth === 0 && /[\s>+~]/.test(ch)) { if (current) result.push(current); current = ''; continue; }
    current += ch;
  }
  if (current) result.push(current);
  return result;
}

/** The simple selectors a compound requires: type, classes, ids, attributes, pseudo-element. */
function parts(compound) {
  const plain = dropPseudoClasses(compound);
  const pseudoElement = (/::([\w-]+)/.exec(plain) || [])[1] ?? '';
  const rest = plain.replace(/::[\w-]+(\([^)]*\))?/g, '');
  const type = (/^([a-z][\w-]*|\*)/i.exec(rest) || [])[1]?.toLowerCase() ?? '';
  const simple = [...rest.matchAll(/\.[\w-]+|#[\w-]+|\[[^\]]*\]/g)].map(m => m[0].replace(/\s+/g, ''));
  return { required: new Set([...(type && type !== '*' ? [type] : []), ...simple]), pseudoElement };
}

function shape(selector) {
  const list = compounds(selector);
  const subject = parts(list.at(-1) ?? '');
  const ancestors = new Set(list.slice(0, -1).flatMap(compound => [...parts(compound).required]));
  return { subject, ancestors };
}

function hasSimple(set, required) {
  if (set.has(required)) return true;
  if (!/^\[[\w-]+\]$/.test(required)) return false;
  const prefix = required.slice(0, -1);
  return [...set].some(item => item.startsWith(prefix) && /^[=~|^$*]/.test(item.slice(prefix.length, -1)));
}

export function covers(cover, glass) {
  const c = shape(cover), g = shape(glass);
  if (!c.subject.required.size && !c.subject.pseudoElement) return false;
  if (c.subject.pseudoElement !== g.subject.pseudoElement) return false;
  for (const simple of c.subject.required) if (!hasSimple(g.subject.required, simple)) return false;
  for (const simple of c.ancestors) if (!hasSimple(g.ancestors, simple)) return false;
  return true;
}

const stripDocRoot = selector => selector.replace(/^(?:(?:html|body|:root)(?:\[[^\]]*\]|:[\w-]+)*\s+)+/i, '');
const hasStatePseudo = selector => /:(?:hover|active|focus|focus-visible)\b/i.test(compounds(selector).at(-1) ?? '');

export function isSolidFill(value) {
  const clean = value.replace(/!important$/i, '').trim();
  if (!clean || NOT_GLASS.has(clean.toLowerCase()) || clean.toLowerCase() === 'transparent') return false;
  const base = splitTop(clean, ',').at(-1) ?? '';
  if (!base || /\btransparent\b/i.test(base) || TRANSLUCENT_TOKENS.test(base)) return false;
  if (/(?:rgba?|hsla?|oklch|oklab|color)\([^)]*\/\s*(?:0?\.\d+|0%?|\d{1,2}%)\s*\)/i.test(base)) return false;
  return true;
}

/** Selectors in `cover` (excluding `SCRIM_SURFACES`) that lack a solid fill fallback under `COVER_PREFIX`. */
export function unbacked(files, cover) {
  const solidBg = [], solidVars = new Map(), hiddenPseudos = [];
  const glassSelectors = [], varBackgrounds = [], varDefinitions = new Map();
  for (const { file, css } of files) {
    for (const rule of parseRules(css)) {
      const flatTargets = [];
      for (const selector of rule.selectors) {
        const compact = selector.replace(/\s+/g, ' ').trim();
        const match = FLAT_PREFIX.exec(compact);
        if (match) flatTargets.push(...expandIs(compact.slice(match[0].length).trim()).map(stripDocRoot));
      }
      if (flatTargets.length) {
        for (const { property, value } of rule.declarations) {
          if ((property === 'background' || property === 'background-color') && isSolidFill(value)) solidBg.push(...flatTargets);
          else if (property.startsWith('--') && isSolidFill(value)) {
            if (!solidVars.has(property)) solidVars.set(property, []);
            solidVars.get(property).push(...flatTargets);
          } else if (property === 'content' && /^none\b/i.test(value)) hiddenPseudos.push(...flatTargets);
        }
        continue;
      }
      const glass = rule.declarations.some(isGlass);
      for (const selector of rule.selectors) {
        for (const expanded of expandIs(selector)) {
          const clean = stripDocRoot(expanded);
          if (glass) glassSelectors.push(clean);
          for (const { property, value } of rule.declarations) {
            if ((property === 'background' || property === 'background-color') && !hasStatePseudo(clean)) {
              const prop = (/^var\(\s*(--[\w-]+)/.exec(value) || [])[1];
              if (prop) varBackgrounds.push({ file, selector: clean, prop });
            } else if (property.startsWith('--')) {
              if (!varDefinitions.has(property)) varDefinitions.set(property, []);
              varDefinitions.get(property).push({ file, selector: clean });
            }
          }
        }
      }
    }
  }
  const hasSolid = (entry, target) => {
    if (solidBg.some(flat => covers(flat, target))) return true;
    if (target.includes('::') && hiddenPseudos.some(flat => covers(flat, target))) return true;
    for (const { file, selector, prop } of varBackgrounds) {
      if (!covers(selector, target) && !covers(target, selector) && !covers(entry, selector)) continue;
      const setters = solidVars.get(prop) ?? [];
      if (!setters.length) continue;
      const definitions = (varDefinitions.get(prop) ?? []).filter(def => def.file === file);
      if (setters.some(setter => covers(setter, target) || covers(setter, selector) || definitions.some(def => covers(setter, def.selector)))) return true;
    }
    return false;
  };
  return cover.filter(raw => {
    if (SCRIM_SURFACES.has(raw)) return false;
    const entry = stripDocRoot(raw);
    const matched = glassSelectors.filter(glass => covers(entry, glass));
    const targets = matched.length ? matched : [entry];
    return !targets.every(target => hasSolid(entry, target));
  });
}

/** The selectors motion.css clears the blur from under the costly-paint/streaming prefix. */
export function coverList(motionCss) {
  const list = [];
  for (const rule of parseRules(motionCss)) {
    const cleared = new Set(rule.declarations.filter(isCleared).map(declaration => declaration.property));
    if (![...BACKDROP].every(property => cleared.has(property))) continue;
    for (const selector of rule.selectors) {
      const compact = selector.replace(/\s+/g, ' ').trim();
      if (!compact.startsWith(COVER_PREFIX)) continue;
      // The blur holds through the flat-look fade-in (motion.css "Blur order"), then drops like the rest of the list.
      const rest = compact.slice(COVER_PREFIX.length).replace(/^:not\(\[data-flat-fade=in\]\)/, '');
      // The prefix must be followed by a descendant combinator: only then does every listed surface below <html> match.
      if (!/^ /.test(rest)) continue;
      list.push(...expandIs(rest.trim()));
    }
  }
  return list;
}

/** Glass selectors not covered, as `file: selector`. */
export function uncovered(files, cover) {
  const missing = [];
  for (const { file, css } of files) {
    for (const rule of parseRules(css)) {
      if (!rule.declarations.some(isGlass)) continue;
      for (const selector of rule.selectors) {
        const alternatives = expandIs(selector);
        if (!alternatives.every(glass => cover.some(c => covers(c, glass)))) missing.push(`${file}: ${selector.replace(/\s+/g, ' ')}`);
      }
    }
  }
  return missing;
}

function cssFiles(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap(entry => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return cssFiles(path);
    return entry.name.endsWith('.css') ? [path] : [];
  });
}

const motionCss = readFileSync(MOTION, 'utf8');
const cover = coverList(motionCss);
const srcFiles = cssFiles(SRC).map(path => ({ file: relative(ROOT, path), css: readFileSync(path, 'utf8') }))
  .filter(({ file }) => !(file in SEPARATE_WINDOWS));

test('separate-window sheets are only loaded where streaming and costly paint are never set', () => {
  for (const [sheet, entry] of Object.entries(SEPARATE_WINDOWS)) {
    assert.ok(readFileSync(join(ROOT, sheet), 'utf8').length, `${sheet} is missing; drop it from SEPARATE_WINDOWS`);
    assert.doesNotMatch(readFileSync(join(ROOT, entry), 'utf8'), PAGE_STATE_IMPORT, `${entry} now loads the page state, so ${sheet} needs the glass list`);
  }
});

test('motion.css has a costly-paint/streaming glass list', () => {
  assert.ok(cover.length > 20, `expected the glass list under ${COVER_PREFIX}, found ${cover.length} selectors`);
});

test('every src/ glass rule is covered by the costly-paint/streaming list in motion.css', () => {
  const glassRules = srcFiles.reduce((count, { css }) => count + parseRules(css).filter(rule => rule.declarations.some(isGlass)).length, 0);
  assert.ok(glassRules > 20, `the scan found only ${glassRules} glass rules; the parser is likely broken`);
  assert.deepEqual(uncovered(srcFiles, cover), [], 'add these surfaces to the html:is([data-costly-paint],[data-streaming]) list in src/motion.css (and give each a solid fill)');
});

test('the scrub preview uses the solid background token when backdrop blur is suppressed', () => {
  const preview = readFileSync(join(SRC, 'thread-scroll-indicator.css'), 'utf8');
  const flat = parseRules(preview).find(rule => rule.selectors.includes(`:where(${COVER_PREFIX}) .thread-scroll-preview`));
  assert.equal(flat?.declarations.find(({ property }) => property === 'background')?.value, 'var(--bg)');
});

test('the guard fails a new glass surface that is missing from the list', () => {
  const fixture = {
    file: 'src/fixture.css',
    css: `/* a new frosted panel */
      .brand-new-glass{background:rgb(0 0 0 / .4);-webkit-backdrop-filter:blur(12px);backdrop-filter:blur(12px)}
      @media (min-width: 10px){ .composer .nested-new{backdrop-filter:var(--glass-blur)} }
      .sidebar{ .task-actions{backdrop-filter:blur(4px)} }
      .toast:hover{backdrop-filter:saturate(1.2) blur(8px)}
      .gone{backdrop-filter:none}`,
  };
  assert.deepEqual(uncovered([fixture], cover), [
    'src/fixture.css: .brand-new-glass',
    'src/fixture.css: .composer .nested-new',
  ]);
});

test('every non-scrim selector in the costly-paint/streaming list gets a solid fill fallback', () => {
  for (const scrim of SCRIM_SURFACES) {
    assert.ok(cover.includes(scrim), `${scrim} is no longer in the glass list; drop it from SCRIM_SURFACES`);
  }
  assert.deepEqual(unbacked(srcFiles, cover), [], 'give each stripped glass surface a solid token fill under html:is([data-costly-paint],[data-streaming])');
});

test('the guard fails a stripped glass surface with no solid fill or a translucent fallback', () => {
  const withMotion = edit => {
    const nextMotion = edit(motionCss);
    const nextFiles = srcFiles.map(entry => entry.file === 'src/motion.css' ? { ...entry, css: nextMotion } : entry);
    return unbacked(nextFiles, coverList(nextMotion));
  };
  const addOrphan = css => css.replace(':is(.dialog-plate,.dialog-scrim,', ':is(.dialog-plate,.orphan-glass,.dialog-scrim,');
  assert.deepEqual(withMotion(addOrphan), ['.orphan-glass']);
  assert.deepEqual(
    withMotion(css => `${addOrphan(css)}\n${COVER_PREFIX} .orphan-glass{background:var(--ds-card,var(--panel))}`),
    ['.orphan-glass'],
  );
  assert.deepEqual(
    withMotion(css => `${addOrphan(css)}\n${COVER_PREFIX} .orphan-glass{background:color-mix(in srgb,var(--panel) 80%,transparent)}`),
    ['.orphan-glass'],
  );
  assert.deepEqual(
    withMotion(css => `${addOrphan(css)}\n${COVER_PREFIX} .orphan-glass{background:var(--panel)}`),
    [],
  );
  assert.deepEqual(
    withMotion(css => css
      .replace(`${COVER_PREFIX} .colab-pip,\nhtml[data-solid-surfaces] .colab-pip{--cp-fill:var(--bg);--cp-ring:var(--bg)}`, '')
      .replace(`${COVER_PREFIX} :is(.web-modal-card,.web-conn-banner){background:color-mix(in srgb,var(--text) 3%,var(--bg))}`, '')),
    ['.cp-card', '.cp-pill', '.web-conn-banner', '.web-modal-card'],
  );
});

test('covers() compares subject and ancestors', () => {
  assert.ok(covers('.sidebar .task-actions', '.sidebar .task-row:not(:hover)>.task-actions'));
  assert.ok(covers('.toast', 'html[data-theme="dark"] .toast'));
  assert.ok(covers('.workspace[data-scene]', '.workspace[data-scene="wallpaper"]'));
  assert.ok(!covers('.workspace[data-scene="wallpaper"]', '.workspace[data-scene]'));
  assert.ok(!covers('.sidebar .task-actions', '.task-actions'), 'a cover with an ancestor is narrower than a bare selector');
  assert.ok(!covers('.conversation-pane::before', '.conversation-pane'), 'pseudo-elements must match');
  assert.ok(!covers('*', '.toast'), 'universal selectors are rejected');
  assert.ok(!covers(':root', '.toast'), 'empty pseudo-class subjects do not cover named surfaces');
  assert.ok(covers('dialog::backdrop', 'dialog.jev-dialog::backdrop'));
});

/** Rules keyed on html[data-idle-shed] that set anything but an animation (the shed only stops running pulses), as
 * `file: selector { property }`. main.ts sets the attribute a few seconds after a turn and clears it on the next click:
 * any look tied to it flashes the UI. */
export function idleShedLooks(files) {
  const found = [];
  for (const { file, css } of files) {
    for (const rule of parseRules(css)) {
      const keyed = rule.selectors.filter(selector => selector.includes('data-idle-shed'));
      const looks = rule.declarations.filter(({ property }) => !/^(-webkit-)?animation(-|$)/.test(property));
      for (const selector of keyed) for (const { property } of looks) found.push(`${file}: ${selector.replace(/\s+/g, ' ')} { ${property} }`);
    }
  }
  return found;
}

test('an idle memory shed changes no look: no src/ rule keyed on data-idle-shed sets more than an animation', () => {
  const all = cssFiles(SRC).map(path => ({ file: relative(ROOT, path), css: readFileSync(path, 'utf8') }));
  assert.ok(all.some(({ css }) => css.includes('data-idle-shed')), 'the scan sees the pulse rules that stop under a shed');
  assert.deepEqual(idleShedLooks(all), []);
});

test('the idle-shed guard fails a planted look and passes a stopped pulse', () => {
  const planted = [{ file: 'x.css', css: '@media(prefers-reduced-motion:no-preference){:where(html:not([data-idle-shed])) .a{animation:state-pulse 1s infinite}}html:is([data-streaming],[data-idle-shed]) .a{background:red;-webkit-animation-name:none}' }];
  assert.deepEqual(idleShedLooks(planted), ['x.css: html:is([data-streaming],[data-idle-shed]) .a { background }']);
});
