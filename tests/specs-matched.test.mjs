import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { matchesGlob } from 'node:path';
import test from 'node:test';

// playwright.config.ts lists specs by name; a spec missing from testMatch silently never runs.
test('every tests/*.spec.ts is matched by the Playwright testMatch', () => {
  const config = readFileSync('playwright.config.ts', 'utf8');
  const list = config.match(/testMatch:\s*\[([^\]]*)\]/)?.[1];
  assert.ok(list, 'testMatch array not found in playwright.config.ts');
  const perf = config.match(/perfSpecs\s*=[^[]*\[([^\]]*)\]/)?.[1] ?? '';
  const globs = [...`${list},${perf}`.matchAll(/'([^']+)'/g)].map((m) => m[1]);
  const unmatched = readdirSync('tests')
    .filter((name) => name.endsWith('.spec.ts'))
    .filter((name) => !globs.some((glob) => matchesGlob(`tests/${name}`, glob)));
  assert.deepEqual(unmatched, [], 'add these specs to testMatch in playwright.config.ts');
});
