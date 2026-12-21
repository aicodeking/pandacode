// The i18n guardrail: catalogs stay complete and placeholder-faithful, and every
// wrapped UI string in src/ has a translation. See src/locales/GLOSSARY.md.
// Catalogs land one locale per PR, so src/locales/ is discovered, never listed: a
// checkout may hold any subset of them, and each one it holds is checked.
import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { LANGUAGES, resolveSystemLocale } from '../src/i18n.ts';
import ts from 'typescript';

const srcDir = fileURLToPath(new URL('../src', import.meta.url));
const localesDir = `${srcDir}/locales`;
const tauriSrc = fileURLToPath(new URL('../src-tauri/src', import.meta.url));

/** Catalogs that only override part of a base table (the English source, the Taiwan table). Every other catalog is full. */
const PARTIAL = new Set(['en-GB', 'zh-Hant-HK']);

const discovered = [];
const loadErrors = [];
const catalogFiles = existsSync(localesDir) ? readdirSync(localesDir).filter(name => name.endsWith('.ts')).sort() : [];
for (const name of catalogFiles) {
  try {
    discovered.push([name.slice(0, -'.ts'.length), await import(pathToFileURL(`${localesDir}/${name}`).href)]);
  } catch (error) {
    loadErrors.push(`${name}: ${error.message}`);
  }
}
const shipped = id => discovered.some(([name]) => name === id);
/** A catalog that exports no object reads as an empty table; the load test reports it by name. */
const table = value => value && typeof value === 'object' ? value : {};
const catalogOf = id => table(discovered.find(([name]) => name === id)?.[1].default);
const backendOf = id => table(discovered.find(([name]) => name === id)?.[1].backend);

/** The full catalogs this checkout ships: every wrapped key in src/ must exist in each, translated. */
const FULL_CATALOGS = discovered.filter(([id]) => !PARTIAL.has(id)).map(([id, module]) => [id, table(module.default)]);
/** Every catalog checked for placeholder fidelity, overrides included. */
const ALL_CATALOGS = discovered.map(([id, module]) => [id, table(module.default)]);
/** The full backend tables this checkout ships: the stable Rust error set must be covered by each. */
const FULL_BACKENDS = discovered.filter(([id]) => !PARTIAL.has(id)).map(([id, module]) => [id, table(module.backend)]);

const signature = value => (value.match(/\{\d+\}/g) ?? []).sort().join(',');

/** Recursively lists .rs files under a directory. */
function rustFiles(dir) {
  const out = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === 'target' || entry.name === 'tests.rs' || /^tests_.*\.rs$/.test(entry.name)) continue;
    const full = `${dir}/${entry.name}`;
    if (entry.isDirectory()) out.push(...rustFiles(full));
    else if (entry.name.endsWith('.rs')) out.push(full);
  }
  return out;
}

/** Masks test-only items, not the rest of a file that also contains production code. */
function productionRust(text) {
  const tokens = [...text.matchAll(/\/\/[^\n]*|\/\*[\s\S]*?\*\/|(?:br|r)(#*)"[\s\S]*?"\1|b?"(?:[^"\\]|\\[\s\S])*"|b?'(?:[^'\\\n]|\\(?:u\{[\da-fA-F]+\}|x[\da-fA-F]{2}|[\s\S]))'|\w+|[^\s]/g)];
  const ranges = [];
  for (let i = 0; i < tokens.length; i++) {
    if (tokens[i][0].startsWith('//') || tokens[i][0].startsWith('/*')) continue;
    if (tokens.slice(i, i + 7).map(token => token[0]).join('') !== '#[cfg(test)]') continue;
    const start = tokens[i].index;
    let braces = 0, brackets = 0, parens = 0;
    for (i += 7; i < tokens.length; i++) {
      const token = tokens[i][0];
      if (token === '[') brackets++;
      else if (token === ']') brackets--;
      else if (token === '(') parens++;
      else if (token === ')') parens--;
      else if (token === '{') braces++;
      else if (token === '}') {
        if (--braces === 0 && brackets === 0 && parens === 0) break;
      } else if ((token === ';' || token === ',') && braces === 0 && brackets === 0 && parens === 0) break;
    }
    assert.ok(i < tokens.length, 'unterminated cfg(test) item');
    ranges.push([start, tokens[i].index + tokens[i][0].length]);
  }
  for (const [start, end] of ranges.reverse()) text = text.slice(0, start) + ' '.repeat(end - start) + text.slice(end);
  return text;
}

test('Rust extraction excludes cfg(test) blocks and items without dropping later production errors', () => {
  const source = `#[cfg(test)] mod tests { fn fixture() { Err("Fixture only"); let s = r#"}"#; } }
    fn before() { Err("Production before"); }
    #[cfg(test)] if fail_save() { return Err("Injected failure"); }
    #[cfg(test)] mod external_tests;
    fn after() { Err("Production after"); }`;
  const production = productionRust(source);
  for (const key of ['Fixture only', 'Injected failure']) assert.ok(!production.includes(key));
  for (const key of ['Production before', 'Production after']) assert.ok(production.includes(key));
});

test('every catalog in src/locales/ loads and names a registered locale', () => {
  assert.deepEqual(loadErrors, [], 'every catalog imports (zh-Hant-HK imports zh-Hant-TW.ts, so it needs that file beside it)');
  const registered = new Set(LANGUAGES.map(language => language.id));
  for (const [id, module] of discovered) {
    assert.ok(registered.has(id), `src/locales/${id}.ts is not a registered locale: add ${id} to src/i18n.ts (Locale, LOCALES, LANGUAGES, resolveSystemLocale)`);
    assert.ok(module.default && typeof module.default === 'object', `${id}.ts exports its UI table as the default export`);
    if (!PARTIAL.has(id)) assert.ok(module.backend && typeof module.backend === 'object', `${id}.ts exports its Rust error table as \`backend\``);
  }
});

/** Uses cooked literal text, just like t() at runtime, without matching prose or comments. */
function extractCalls(text) {
  const keys = [];
  const source = ts.createSourceFile('catalog.ts', text, ts.ScriptTarget.Latest, true);
  const isT = node => ts.isIdentifier(node) && node.text === 't';
  function visit(node) {
    if (ts.isCallExpression(node) && isT(node.expression) && node.arguments.length >= 1) {
      const value = node.arguments[0];
      if (ts.isStringLiteral(value) || ts.isNoSubstitutionTemplateLiteral(value)) keys.push(value.text);
    } else if (ts.isTaggedTemplateExpression(node) && isT(node.tag)) {
      const value = node.template;
      keys.push(ts.isNoSubstitutionTemplateLiteral(value) ? value.text
        : value.head.text + value.templateSpans.map((span, index) => `{${index}}${span.literal.text}`).join(''));
    }
    ts.forEachChild(node, visit);
  }
  visit(source);
  return keys;
}

function extractKeys(text) { return new Set(extractCalls(text)); }

test('key extraction ignores template suffixes, examples, comments and other tags', () => {
  const source = [
    'const label = `Switch to ${next}`;',
    'const example = "t(\'Not a key\')";',
    '// t`Not a tagged key`',
    '/* t("Not a call") */',
    'const html = htmlTag`text`;',
    'object.t("Not the translator");',
    'const hint = `A plain object`;',
  ].join('\n');
  assert.deepEqual([...extractKeys(source)], []);
});

test('key extraction preserves escaped text and traverses nested template expressions', () => {
  const source = String.raw`const a = t('\n[Display truncated]');
    const b = t("Say \"hello\"");
    const c = t\`Outer \${({ nested: \`value \${t('Inner')}\` }).nested} end\`;
    const d = t\`Line\n\${value} and \${other}\`;
    const e = t(\`Static template\`);
    const f = t('Call {0}', value);`.replace(/\\`/g, '`').replace(/\\\$/g, '$');
  assert.deepEqual([...extractKeys(source)].sort(), [
    '\n[Display truncated]', 'Say "hello"', 'Outer {0} end', 'Inner', 'Line\n{0} and {1}', 'Static template', 'Call {0}',
  ].sort());
});

/** Empty when both tables hold the same keys; otherwise the first differing keys, so a failure names them. */
function keySetGaps(table, reference) {
  const missing = Object.keys(reference).filter(key => table[key] === undefined);
  const extra = Object.keys(table).filter(key => reference[key] === undefined);
  if (!missing.length && !extra.length) return '';
  const list = keys => keys.slice(0, 10).map(key => JSON.stringify(key)).join(', ');
  return `; missing ${missing.length}: ${list(missing)}; extra ${extra.length}: ${list(extra)}`;
}

test('full catalogs share one key set, every value translated', t => {
  if (!FULL_CATALOGS.length) return t.skip('no full catalog in this checkout');
  const [referenceName, reference] = FULL_CATALOGS[0];
  for (const [name, catalog] of FULL_CATALOGS) {
    assert.equal(keySetGaps(catalog, reference), '', `${name} covers the same keys as ${referenceName}`);
    for (const [key, value] of Object.entries(catalog)) {
      assert.ok(value.trim(), `empty ${name} value for ${JSON.stringify(key)}`);
    }
  }
});

test('zh-Hans values are translated, not left in English', t => {
  if (!shipped('zh-Hans')) return t.skip('zh-Hans is not in this checkout');
  for (const [key, value] of Object.entries(catalogOf('zh-Hans'))) {
    assert.equal(/\b(the|and|of|to|for)\b/.test(value) && !/[a-zA-Z]{4,}/.test(value), false, `zh-Hans value looks untranslated for ${JSON.stringify(key)}: ${value}`);
  }
});

test('every key keeps its placeholder signature in every catalog', t => {
  if (!ALL_CATALOGS.length) return t.skip('no catalog in this checkout');
  for (const [name, catalog] of ALL_CATALOGS) {
    for (const [key, value] of Object.entries(catalog)) {
      assert.equal(signature(value), signature(key), `${name} placeholder mismatch for ${JSON.stringify(key)}: ${JSON.stringify(value)}`);
    }
  }
});

test('zh-Hant-HK is the Taiwan table plus HK vocabulary, nothing dropped', t => {
  const zhHantHk = catalogOf('zh-Hant-HK'), zhHantTw = catalogOf('zh-Hant-TW');
  if (!shipped('zh-Hant-HK') || !shipped('zh-Hant-TW')) return t.skip('zh-Hant-HK and zh-Hant-TW are not both in this checkout');
  for (const [key, value] of Object.entries(zhHantHk)) {
    assert.equal(signature(value), signature(zhHantTw[key] ?? key), `HK override changed placeholders for ${JSON.stringify(key)}`);
  }
  for (const key of Object.keys(zhHantTw)) {
    assert.notEqual(zhHantHk[key], undefined, `HK dropped the Taiwan key ${JSON.stringify(key)}`);
  }
  assert.deepEqual(Object.keys(backendOf('zh-Hant-HK')).sort(), Object.keys(backendOf('zh-Hant-TW')).sort(), 'zh-Hant-HK backend covers the Taiwan table');
});

test('en-GB only respells known source keys, and stays partial', t => {
  if (!shipped('en-GB')) return t.skip('en-GB is not in this checkout');
  const enGb = catalogOf('en-GB');
  // The source key space is known through the full catalogs; with none shipped, only the spelling overrides are checked.
  for (const key of Object.keys(enGb)) {
    assert.ok(FULL_CATALOGS.every(([, catalog]) => catalog[key] !== undefined), 'en-GB shares the key space with the source');
  }
  assert.ok(enGb['Colors'] === 'Colours');
  assert.ok(Object.keys(enGb).length > 5, 'en-GB has its spelling overrides');
  for (const key of Object.keys(backendOf('en-GB'))) assert.ok(FULL_BACKENDS.every(([, table]) => table[key] !== undefined), 'en-GB backend keys are real error strings');
});

test('every wrapped t() key in src/ is present in every full catalog', () => {
  const files = readdirSync(srcDir).filter(name => name.endsWith('.ts') && !/^(preview|locales|i18n\.ts|entry\.ts)/.test(name));
  const missing = [];
  const referenced = new Set();
  const callSites = new Map();
  for (const file of files) {
    for (const key of extractCalls(readFileSync(`${srcDir}/${file}`, 'utf8'))) {
      referenced.add(key);
      if (!callSites.has(key)) callSites.set(key, new Map());
      const counts = callSites.get(key);
      counts.set(file, (counts.get(file) ?? 0) + 1);
      for (const [name, catalog] of FULL_CATALOGS) {
        if (catalog[key] === undefined) missing.push(`${name}: ${JSON.stringify(key)} (${file})`);
      }
    }
  }
  // Guard each catalog key and call count in each file: another call elsewhere
  // must not hide a removed translation. File names, rather than line numbers, survive formatting.
  // Intentional copy changes or file moves require updating this snapshot.
  const snapshot = JSON.parse(readFileSync(new URL('./fixtures/i18n-call-sites.json', import.meta.url), 'utf8'));
  for (const [key, expectedFiles] of Object.entries(snapshot)) {
    for (const [file, count] of Object.entries(expectedFiles)) {
      assert.ok((callSites.get(key)?.get(file) ?? 0) >= count, `translation call removed from ${file}: ${JSON.stringify(key)} (expected at least ${count})`);
    }
  }
  // These catalog-backed calls were lost in the rebase; guard the reverse direction too.
  const restored = JSON.parse(readFileSync(new URL('./fixtures/i18n-restored-static-keys.json', import.meta.url), 'utf8'));
  for (const key of restored) assert.ok(referenced.has(key), `translation call removed: ${JSON.stringify(key)}`);
  assert.equal(missing.length, 0, `untranslated keys (add them to src/locales):\n${missing.slice(0, 20).join('\n')}`);
});

test('system locale mapping follows the documented resolution', () => {
  assert.equal(resolveSystemLocale([]), 'en-US');
  assert.equal(resolveSystemLocale(['en-US', 'zh-CN']), 'en-US');
  assert.equal(resolveSystemLocale(['zh-CN']), 'zh-Hans');
  assert.equal(resolveSystemLocale(['zh', 'en']), 'zh-Hans');
  assert.equal(resolveSystemLocale(['zh-SG']), 'zh-Hans');
  assert.equal(resolveSystemLocale(['zh-Hans-CN']), 'zh-Hans');
  assert.equal(resolveSystemLocale(['zh-TW']), 'zh-Hant-TW');
  assert.equal(resolveSystemLocale(['zh-Hant-TW', 'en']), 'zh-Hant-TW');
  assert.equal(resolveSystemLocale(['zh-HK']), 'zh-Hant-HK');
  assert.equal(resolveSystemLocale(['zh-MO']), 'zh-Hant-HK');
  assert.equal(resolveSystemLocale(['zh-Hant-HK']), 'zh-Hant-HK');
  assert.equal(resolveSystemLocale(['zh-Hant']), 'zh-Hant-TW');
  assert.equal(resolveSystemLocale(['en-GB']), 'en-GB');
  assert.equal(resolveSystemLocale(['en-AU']), 'en-GB');
  assert.equal(resolveSystemLocale(['en-NZ']), 'en-GB');
  assert.equal(resolveSystemLocale(['en-IE']), 'en-GB');
  assert.equal(resolveSystemLocale(['en-ZA']), 'en-GB');
  assert.equal(resolveSystemLocale(['en-SG']), 'en-GB');
  assert.equal(resolveSystemLocale(['en-IN']), 'en-GB');
  assert.equal(resolveSystemLocale(['de']), 'de');
  assert.equal(resolveSystemLocale(['de-AT']), 'de');
  assert.equal(resolveSystemLocale(['de-DE', 'en']), 'de');
  assert.equal(resolveSystemLocale(['es']), 'es');
  assert.equal(resolveSystemLocale(['es-419']), 'es');
  assert.equal(resolveSystemLocale(['fr']), 'fr');
  assert.equal(resolveSystemLocale(['fr-CA']), 'fr');
  assert.equal(resolveSystemLocale(['it']), 'it');
  assert.equal(resolveSystemLocale(['ja']), 'ja');
  assert.equal(resolveSystemLocale(['ja-JP']), 'ja');
  assert.equal(resolveSystemLocale(['ko']), 'ko');
  assert.equal(resolveSystemLocale(['pl']), 'pl');
  assert.equal(resolveSystemLocale(['pt']), 'pt-BR');
  assert.equal(resolveSystemLocale(['pt-PT']), 'pt-BR');
  assert.equal(resolveSystemLocale(['pt-BR']), 'pt-BR');
  assert.equal(resolveSystemLocale(['ru']), 'ru');
  // Unsupported languages are skipped; the first supported candidate wins.
  assert.equal(resolveSystemLocale(['nl-NL', 'zh-HK']), 'zh-Hant-HK');
});

test('only locales with a catalog in this build are offered or resolved', async () => {
  // The preference lives in localStorage and auto mode reads the browser languages; shims stand in for both.
  globalThis.document ??= { documentElement: { lang: 'en' } };
  const saved = new Map([['pandacode.language', 'ru']]);
  const shims = { localStorage: { getItem: key => saved.get(key) ?? null }, navigator: { languages: ['de-DE'] } };
  const previous = Object.keys(shims).map(name => [name, Object.getOwnPropertyDescriptor(globalThis, name)]);
  for (const [name, value] of Object.entries(shims)) Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
  const i18n = await import('../src/i18n.ts');
  try {
    i18n.setAvailableLocales([]);
    assert.deepEqual(i18n.availableLocales(), ['en-US'], 'source English needs no catalog');
    assert.equal(i18n.languagePref(), 'auto', 'a saved choice without a catalog reads as the system default');
    assert.equal(i18n.resolvedLocale('ru'), 'en-US');
    assert.equal(i18n.resolvedLocale('auto'), 'en-US', 'a system language without a catalog runs as English');
    i18n.setAvailableLocales(['ru', 'en-GB', 'not-a-locale']);
    assert.deepEqual(i18n.availableLocales(), ['en-US', 'en-GB', 'ru'], 'LOCALES order, unknown ids dropped');
    assert.equal(i18n.languagePref(), 'ru');
    assert.equal(i18n.resolvedLocale('ru'), 'ru');
    i18n.setAvailableLocales(['de']);
    assert.equal(i18n.resolvedLocale('auto'), 'de', 'a system language with a catalog resolves');
    // entry.ts maps import.meta.glob keys to locales with this.
    assert.equal(i18n.catalogLocale('./locales/pt-BR.ts'), 'pt-BR');
    assert.equal(i18n.catalogLocale('./locales/unknown.ts'), undefined, 'a catalog must be a registered locale');
    assert.equal(i18n.catalogLocale('./locales/nested/de.ts'), undefined);
    i18n.setAvailableLocales(LANGUAGES.map(language => language.id));
    assert.equal(i18n.availableLocales().length, LANGUAGES.length, 'every language the picker can name is a locale');
  } finally {
    for (const [name, descriptor] of previous) {
      if (descriptor) Object.defineProperty(globalThis, name, descriptor);
      else delete globalThis[name];
    }
    i18n.setAvailableLocales([]);
  }
});

test('t() translates statics and substitutes tagged values in one pass', async () => {
  // setActiveLocale touches <html lang>; the shim stands in for the DOM.
  globalThis.document ??= { documentElement: { lang: 'en' } };
  const i18n = await import('../src/i18n.ts');
  i18n.registerCatalog('zh-Hans', { 'New task': '新任务', 'Copied {0}': '已复制 {0}', 'Remove {0}?': '移除 {0}？', 'Sending next…': '正在发送下一条…' });
  i18n.setActiveLocale('zh-Hans');
  try {
    assert.equal(i18n.t('New task'), '新任务');
    assert.equal(i18n.t('Missing key'), 'Missing key');
    const name = 'a {0} sneaky {1} value';
    assert.equal(i18n.t`Copied ${name}`, '已复制 a {0} sneaky {1} value');
    assert.equal(i18n.t`Remove ${'我的文件'}?`, '移除 我的文件？');
    // A catalog-only check misses a deleted call. Keep this previously lost call referenced.
    const queueKeys = extractKeys(readFileSync(`${srcDir}/message-queue.ts`, 'utf8'));
    assert.ok(queueKeys.has('Sending next…'), 'the sending status must retain its translation call');
    assert.equal(i18n.t('Sending next…'), '正在发送下一条…');
  } finally {
    i18n.setActiveLocale('en-US');
  }
});

test('dynamically translated key sets (stored stream statuses) are covered too', () => {
  // statusLabel() looks keys up at render from stored English; extractKeys cannot see them.
  const mainTs = readFileSync(`${srcDir}/main.ts`, 'utf8');
  const setLiteral = mainTs.match(/STREAM_STATUSES = new Set\(\[([^\]]*)\]\)/);
  assert.ok(setLiteral, 'STREAM_STATUSES is still declared in main.ts');
  const keys = [...setLiteral[1].matchAll(/'((?:[^'\\]|\\.)*)'/g)].map(m => m[1].replace(/\\'/g, "'"));
  assert.ok(keys.length >= 5, 'the status set was parsed');
  for (const key of keys) {
    for (const [name, catalog] of FULL_CATALOGS) {
      assert.ok(catalog[key] !== undefined, `dynamic status key missing from ${name}: ${JSON.stringify(key)}`);
    }
  }
});

test('stable Rust error strings are covered by the backend catalogs', () => {
  const literals = new Set();
  for (const file of rustFiles(tauriSrc)) {
    const text = productionRust(readFileSync(file, 'utf8'));
    for (const match of text.matchAll(/Err\(\s*"((?:[^"\\]|\\.)*)"/g)) literals.add(match[1]);
  }
  const sentenceLike = [...literals].filter(s => s.length >= 14 && s[0].isupper === undefined && s[0] === s[0].toUpperCase() && /\p{Lu}/u.test(s[0]) && s.includes(' ') && !/[{}<>/*]/.test(s));
  assert.ok(sentenceLike.length > 500, `expected the full Rust error surface, found ${sentenceLike.length}`);
  // These errors arrived on main after the localization catalogs. Keep them in English
  // until reviewed translations are supplied; new omissions still fail this guard.
  const deferred = new Set(JSON.parse(readFileSync(new URL('./fixtures/i18n-main-english.json', import.meta.url), 'utf8')));
  const missing = [];
  for (const [name, table] of FULL_BACKENDS) {
    for (const key of sentenceLike) if (!deferred.has(key) && table[key] === undefined) missing.push(`${name}: ${key}`);
  }
  assert.equal(missing.length, 0, `backend errors missing translations:\n${missing.join('\n')}`);
  for (const [name, table] of FULL_BACKENDS) {
    for (const [key, value] of Object.entries(table)) {
      assert.ok(!/\{\d+\}/.test(key) && !/\{\d+\}/.test(value), `${name} backend strings are static, no placeholders`);
    }
    assert.equal(keySetGaps(table, FULL_BACKENDS[0][1]), '', `${name} backend covers the same keys as ${FULL_BACKENDS[0][0]}`);
  }
});

test('Rust-defined slash command descriptions are translated', () => {
  const table = readFileSync(`${tauriSrc}/bots/../slash_commands.rs`, 'utf8');
  const start = table.indexOf('const LOCAL_ACTIONS');
  const end = table.indexOf('];', start);
  const descriptions = [...table.slice(start, end).matchAll(/\(\s*"(\/[^"]*)",\s*\n?\s*"((?:[^"\\]|\\.)*)"/g)].map(m => m[2]);
  assert.ok(descriptions.length >= 10, `parsed the LOCAL_ACTIONS table, found ${descriptions.length}`);
  const missing = [];
  for (const [name, catalog] of FULL_CATALOGS) {
    for (const key of descriptions) if (catalog[key] === undefined) missing.push(`${name}: ${key}`);
  }
  assert.equal(missing.length, 0, `slash descriptions missing translations:\n${missing.join('\n')}`);
});
