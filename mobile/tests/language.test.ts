// The mobile localization core must behave exactly like the desktop's src/i18n.ts:
// same system-locale mapping. The tagged-template/substitution behavior is covered
// desktop-side in tests/i18n.test.mjs (desktop) and here for mobile's own copy.
import test from 'node:test';
import assert from 'node:assert/strict';
import { resolveSystemLocale as mobileResolve, makeTranslate, type Locale } from '../src/i18n/core.ts';
import { resolveSystemLocale as desktopResolve } from '../../src/i18n.ts';
import { CATALOGS } from '../src/i18n/catalogs.ts';

const CASES = [
  [], ['en-US'], ['en'], ['en-GB'], ['en-AU'], ['en-NZ'], ['en-IE'], ['en-ZA'], ['en-SG'], ['en-IN'],
  ['zh'], ['zh-CN'], ['zh-SG'], ['zh-Hans-CN'], ['zh-TW'], ['zh-Hant-TW'], ['zh-HK'], ['zh-MO'],
  ['zh-Hant-HK'], ['zh-Hant'],
  ['de'], ['de-AT'], ['es'], ['es-419'], ['fr'], ['fr-CA'], ['it'], ['ja'], ['ja-JP'],
  ['ko'], ['pl'], ['pt'], ['pt-PT'], ['pt-BR'], ['ru'],
  ['nl-NL', 'zh-HK'],
];

test('system locale mapping is identical to the desktop', () => {
  for (const candidates of CASES) {
    assert.equal(mobileResolve(candidates), desktopResolve(candidates), `mapping differs for ${JSON.stringify(candidates)}`);
  }
});

test('mobile translate substitutes values in one pass, never re-splitting them', () => {
  const t = makeTranslate({ 'Copied {0}': '已复制 {0}' });
  assert.equal(t('Unknown'), 'Unknown', 'missing keys fall back to source English');
  assert.equal(t`Copied ${'a {0} sneaky {1} value'}`, '已复制 a {0} sneaky {1} value');
});

test('catalogs keep placeholder signatures and the full tables agree', () => {
  const signature = (value: string) => (value.match(/\{\d+\}/g) ?? []).sort().join(',');
  for (const [locale, catalog] of Object.entries(CATALOGS)) {
    for (const [key, value] of Object.entries(catalog ?? {})) {
      assert.equal(signature(value!), signature(key), `${locale} placeholder mismatch for ${key}`);
    }
  }
  // Catalogs land one locale per PR, so compare only the tables this checkout ships. Every row but the empty
  // en-GB placeholder is a full table (zh-Hant-HK ships the whole Taiwan table with HK vocabulary) and missing
  // keys silently serve English: an empty or partial row must fail.
  const full = (Object.keys(CATALOGS) as Locale[]).filter(locale => locale !== 'en-GB');
  const [reference, ...others] = full;
  if (!reference) return;
  const keys = Object.keys(CATALOGS[reference]!).sort();
  assert.ok(keys.length > 150, `mobile ${reference} catalog is populated`);
  for (const locale of others) {
    assert.deepEqual(Object.keys(CATALOGS[locale] ?? {}).sort(), keys, `${locale} covers the ${reference} key set`);
  }
});
