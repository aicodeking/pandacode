import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';
import { createClosedVfsVerifier } from '../scripts/loom-ts-verifier.mjs';

const main = "import { n } from './helper'; export const result: number = n;";
const helper = 'export const n = 42;';
const rootNames = ['main.ts'];
const files = { 'main.ts': main, 'helper/index.ts': helper, 'unrelated.ts': 'export {};' };
const digest = text => createHash('sha256').update(text).digest('hex');

function clean(result, hit = false) {
  assert.deepEqual(result.diagnostics, []);
  assert.deepEqual(result.openReads, []);
  assert.equal(result.ok, true);
  assert.equal(result.closed, true);
  assert.equal(result.cacheHit, hit);
}

function fails(result, code) {
  assert.equal(result.cacheHit, false);
  assert.equal(result.ok, false);
  assert.equal(result.closed, true);
  assert.ok(result.diagnostics.some(d => d.code === code), JSON.stringify(result.diagnostics));
}

test('unrelated edit reuses a certificate with pinned lib, options and positive read hashes', () => {
  const verifier = createClosedVfsVerifier({ files: new Map(Object.entries(files)) });
  const a = verifier.verify({ worldId: 'A', rootNames });
  clean(a);
  assert.equal(verifier.stats().version, '5.9.3');
  assert.equal(a.witnesses.reads['main.ts'], digest(main));
  assert.equal(a.witnesses.reads['helper/index.ts'], digest(helper));
  assert.equal(a.witnesses.reads['unrelated.ts'], undefined);
  const es5 = readFileSync(new URL('../node_modules/typescript/lib/lib.es5.d.ts', import.meta.url), 'utf8');
  assert.equal(a.witnesses.reads['.loom-typescript/lib.es5.d.ts'], digest(es5));
  const other = createClosedVfsVerifier({ files, compilerOptions: { strict: false } });
  assert.notEqual(other.stats().envKey, a.envKey);

  const overlay = new Map([['unrelated.ts', 'const bad: number = false;']]);
  clean(verifier.verify({ worldId: 'B', rootNames, overlay }), true);
  // Checking all roots, or changing a dependency, cannot use the narrower pass.
  fails(verifier.verify({ worldId: 'C', overlay }), 2322);
  fails(verifier.verify({ worldId: 'D', rootNames, overlay: { 'helper/index.ts': 'export const n = false;' } }), 2322);
});

test('adding helper.ts shadows helper/index.ts and falsifies the exact missing-file witness', () => {
  const verifier = createClosedVfsVerifier({ files });
  const a = verifier.verify({ worldId: 'A', rootNames });
  clean(a);
  assert.ok(a.witnesses.absentFiles.includes('helper.ts'));
  // No root set, prior positive read, directory existence or listing changes.
  assert.deepEqual(a.witnesses.listings, {});
  a.witnesses.absentFiles.length = 0; // callers cannot corrupt the resident evidence
  const overlay = new Map([['helper.ts', 'export const n: number = "broken";']]);
  const b = verifier.verify({ worldId: 'B', rootNames, overlay });
  fails(b, 2322);
  assert.equal(b.diagnostics[0].file, 'helper.ts');
  assert.equal(b.witnesses.reads['helper/index.ts'], undefined);
  clean(verifier.verify({ worldId: 'A', rootNames }), true);
});

test('delete, rename and broken imports invalidate the pass and restoring the import resolves it', () => {
  const verifier = createClosedVfsVerifier({ files });
  clean(verifier.verify({ rootNames }));
  const deleted = { 'helper/index.ts': null };
  fails(verifier.verify({ rootNames, overlay: deleted }), 2307);
  const renamed = { ...deleted, 'renamed.ts': helper };
  // Use a separate pass as the baseline for rename.
  clean(verifier.verify({ rootNames }));
  fails(verifier.verify({ rootNames, overlay: renamed }), 2307);
  clean(verifier.verify({ rootNames, overlay: { ...renamed, 'main.ts': main.replace('helper', 'renamed') } }));
  const broken = verifier.verify({ rootNames, overlay: { 'main.ts': main.replace('helper', 'missing') } });
  fails(broken, 2307);
  assert.ok(broken.witnesses.absentDirectories.includes('missing'));
  clean(verifier.verify({ rootNames, overlay: { 'main.ts': main.replace('helper', 'missing'), 'missing/index.ts': helper } }));
});

test('a new implicit @types package invalidates a directory listing without changing previous reads', () => {
  const verifier = createClosedVfsVerifier({ files: {
    'main.ts': 'export const flags: Features = { old: true };',
    'node_modules/@types/base/index.d.ts': 'interface Features { old: true }',
  } });
  const a = verifier.verify({ worldId: 'A' });
  clean(a);
  assert.match(a.witnesses.listings['node_modules/@types'], /^[a-f0-9]{64}$/);
  const b = verifier.verify({ worldId: 'B', overlay: {
    'node_modules/@types/new/index.d.ts': 'interface Features { added: string }',
  } });
  fails(b, 2741);
  assert.notEqual(b.witnesses.listings['node_modules/@types'], a.witnesses.listings['node_modules/@types']);
  assert.ok(b.witnesses.reads['node_modules/@types/new/index.d.ts']);
});

test('open snapshots and external probes cannot issue or consume certified passes', () => {
  // The real src/types.ts exists on disk, but is missing from this closed project.
  const projectRoot = fileURLToPath(new URL('../', import.meta.url));
  const verifier = createClosedVfsVerifier({ files, projectRoot });
  const absent = verifier.verify({ rootNames, overlay: { 'main.ts': "export * from './src/types';" } });
  fails(absent, 2307);
  verifier.invalidate();
  for (const external of ['../outside', '../outside/types', '../node_modules/outside']) {
    const result = verifier.verify({ rootNames, overlay: { 'main.ts': "import '" + external + "';" } });
    assert.equal(result.ok, false);
    assert.equal(result.cacheHit, false);
    assert.equal(result.closed, false);
    assert.ok(result.openReads.some(name => name.includes('outside')));
  }
  assert.equal(verifier.stats().worlds, 0);
  clean(verifier.verify({ rootNames }));
  const incomplete = verifier.verify({ worldId: 'partial', rootNames, closed: false });
  assert.deepEqual(incomplete.diagnostics, []);
  assert.equal(incomplete.cacheHit, false);
  assert.equal(incomplete.ok, false);
  assert.equal(incomplete.closed, false);
  assert.equal(verifier.stats().worlds, 1);
  assert.throws(() => verifier.verify({ overlay: { '../escape.ts': '' } }), /project-relative/);
  assert.throws(() => verifier.verify({ overlay: { '.loom-typescript/lib.es5.d.ts': null } }), /project-relative/);
});

test('alias and baseUrl escapes through sealed ancestor node_modules never certify or hit', () => {
  for (const [compilerOptions, specifier] of [
    [{ baseUrl: '.', paths: { alias: ['../node_modules/pkg'] } }, 'alias'],
    [{ paths: { 'alias/*': ['../node_modules/*'] } }, 'alias/pkg'],
    [{ baseUrl: '../node_modules' }, 'pkg'],
    [{ baseUrl: '.', paths: { 'alias/*': ['./*'] } }, 'alias/../node_modules/pkg'],
  ]) {
    const verifier = createClosedVfsVerifier({ compilerOptions, files: { 'main.ts': `import '${specifier}';` } });
    for (let i = 0; i < 2; i++) {
      const result = verifier.verify();
      assert.equal(result.closed, false);
      assert.equal(result.ok, false);
      assert.equal(result.cacheHit, false);
      assert.ok(result.openReads.includes('/node_modules/pkg'), JSON.stringify(result.openReads));
    }
    assert.equal(verifier.stats().worlds, 0);
  }
  const local = createClosedVfsVerifier({
    compilerOptions: { baseUrl: '.', paths: { '@/*': ['./*'] } },
    files: { ...files, 'main.ts': main.replace('./helper', '@/helper') },
  });
  clean(local.verify());
  clean(local.verify(), true);
});

test('four-world LRU promotes hits, evicts stale versions and releases invalidated documents', () => {
  const verifier = createClosedVfsVerifier({ files });
  function check(worldId, hit) {
    clean(verifier.verify({ worldId, rootNames, overlay: { 'helper/index.ts': helper + ' //' + worldId } }), hit);
  }
  for (const id of ['A', 'B', 'C', 'D']) check(id, false);
  check('A', true);
  check('E', false);
  assert.equal(verifier.stats().worlds, 4);
  check('A', true);
  check('B', false);
  verifier.invalidate('A');
  assert.equal(verifier.stats().worlds, 3);
  verifier.invalidate();
  assert.equal(verifier.stats().worlds, 0);
  check('A', false);
});

function daemon(requests, prefix = '') {
  const script = fileURLToPath(new URL('../scripts/loom-ts-verifier.mjs', import.meta.url));
  const input = requests.map((request, id) => JSON.stringify({ ...request, id })).join('\n');
  const child = spawnSync(process.execPath, [script, '--daemon'], { input: prefix + input + '\n', encoding: 'utf8' });
  assert.equal(child.status, 0, child.stderr);
  return child.stdout.trim().split('\n').map(line => JSON.parse(line));
}

test('daemon retains an incomplete base until files are replaced', () => {
  const results = daemon([
    { op: 'verify', files, closed: false }, { op: 'verify' },
    { op: 'verify', closed: true }, { op: 'stats' }, { op: 'verify', files },
  ]);
  for (const result of results.slice(0, 3)) {
    assert.equal(result.closed, false);
    assert.equal(result.cacheHit, false);
    assert.equal(result.ok, false);
  }
  assert.equal(results[3].worlds, 0);
  clean(results[4]);
});

test('failed daemon base replacement invalidates the previous cache', () => {
  const [a, b, bad, stale, fresh] = daemon([
    { op: 'verify', files }, { op: 'verify' },
    { op: 'verify', files: { '../escape.ts': '' } }, { op: 'verify' }, { op: 'verify', files },
  ]);
  clean(a);
  clean(b, true);
  assert.match(bad.error, /project-relative/);
  assert.match(stale.error, /supply files/);
  clean(fresh);
});

test('resident daemon processes NDJSON in order and recovers from malformed input', () => {
  const [error, ...responses] = daemon([
    { op: 'verify', files, rootNames, worldId: 'A' },
    { op: 'verify', rootNames, worldId: 'B', overlay: { 'unrelated.ts': '' } },
    { op: 'stats' }, { op: 'invalidate' }, { op: 'verify', rootNames },
  ], 'bad json\n');
  assert.equal(error.ok, false);
  assert.deepEqual(responses.map(r => r.id), [0, 1, 2, 3, 4]);
  const [a, b, stats, cleared, fresh] = responses;
  clean(a);
  clean(b, true);
  assert.equal(stats.hits, 1);
  assert.equal(stats.misses, 1);
  assert.equal(cleared.worlds, 0);
  clean(fresh);
});

test('real src smoke benchmark for cold, warm edit and certified cross-world hit', t => {
  const read = name => readFileSync(new URL('../' + name, import.meta.url), 'utf8');
  const project = new Map(['loom-governor', 'render-segment', 'types', 'architect-types']
    .map(name => ['src/' + name + '.ts', read('src/' + name + '.ts')]));
  // Use the real declaration boundary for GoalState, keeping the UI dependency
  // graph out of this deliberately small TypeScript project.
  const declaration = ts.transpileDeclaration(read('src/command-center.ts'), {});
  assert.deepEqual(declaration.diagnostics, []);
  project.set('src/command-center.d.ts', declaration.outputText);
  const { compilerOptions } = JSON.parse(read('tsconfig.json'));
  const verifier = createClosedVfsVerifier({ compilerOptions, files: project });
  const cold = verifier.verify({ worldId: 'A' });
  clean(cold);
  const overlay = { 'src/loom-governor.ts': project.get('src/loom-governor.ts') + '\nexport const budget: number = 120;' };
  const edit = verifier.verify({ worldId: 'A', overlay });
  clean(edit);
  const hit = verifier.verify({ worldId: 'B', overlay: { ...overlay, 'notes.md': 'unrelated' } });
  clean(hit, true);
  t.diagnostic('elapsedMs ' + JSON.stringify({ cold: cold.elapsedMs, warmEdit: edit.elapsedMs, crossWorldHit: hit.elapsedMs }));
});

function neverCertified(files, compilerOptions, expectedProbe) {
  const verifier = createClosedVfsVerifier({ files, compilerOptions });
  for (const worldId of ['A', 'B']) {
    const result = verifier.verify({ worldId });
    if (expectedProbe) assert.ok(result.openReads.includes(expectedProbe), JSON.stringify(result.openReads));
    assert.equal(result.closed, false);
    assert.equal(result.ok, false);
    assert.equal(result.cacheHit, false);
    assert.equal(verifier.stats().worlds, 0);
  }
}

test('package targets escaping through sealed node_modules never certify', () => {
  const outside = '../../node_modules/outside.ts';
  for (const pkg of [
    { types: outside }, { typings: outside }, { main: outside }, { module: outside },
    { browser: { './local': outside } }, { typesVersions: { '*': { '*': [outside] } } },
    { exports: { '.': { default: [outside] } } }, { imports: { '#local': '/node_modules/pkg' } },
  ]) neverCertified({ 'main.ts': 'import "./pkg";', 'pkg/package.json': JSON.stringify(pkg) });
});

test('rooted aliases, ambient declarations and augmentations cannot hide external targets', () => {
  for (const name of ['/project/pkg', 'ext']) {
    for (const source of [`import "${name}";`, `declare module "${name}" {}`, `export {}; declare module "${name}" {}`]) {
      neverCertified({ 'main.ts': source }, { baseUrl: '.', paths: { [name]: ['../node_modules/pkg'] } });
    }
  }
});

test('package imports cannot chain through bare paths aliases outside the snapshot', () => {
  for (const imports of [{ '#x': 'ext' }, { '#*': { default: ['e*t'] } }]) {
    neverCertified({
      'main.ts': 'import "#x";',
      'package.json': JSON.stringify({ imports }),
    }, { baseUrl: '.', paths: { ext: ['../node_modules/pkg'] } });
  }
});

for (const [name, file, source, imports] of [
  ['nested wildcard', 'main.ts', 'import "#x";', { '#x': '#inner/x', '#inner/*': 'e*t' }],
  ['redirect to wildcard', 'main.ts', 'import "#a";', { '#a': '#x', '#*': 'e*t' }],
  ['declaration augmentation', 'main.d.ts', 'export {}; declare module "#x" {}', { '#*': 'e*t' }],
]) {
  test('resolver probes external paths through ' + name, () => {
    neverCertified({ [file]: source, 'package.json': JSON.stringify({ imports }) },
      { baseUrl: '.', paths: { ext: ['../node_modules/pkg'] } }, '/node_modules/pkg.ts');
  });
}

test('NodeNext import escapes even when the default require condition resolves locally', () => {
  const imports = { '#x': { import: '#inner/x', require: './local.ts' }, '#inner/*': 'e*t' };
  neverCertified({ 'main.mts': 'import "#x";', 'local.ts': 'export {};', 'package.json': JSON.stringify({ imports }) },
    { module: 'nodenext', baseUrl: '.', paths: { ext: ['../node_modules/pkg.ts'] } }, '/node_modules/pkg.ts');
});

test('cyclic package imports fail closed', () => {
  neverCertified({ 'main.ts': 'import "#x";', 'package.json': '{"imports":{"#x":"#y","#y":"#x"}}' });
});

test('a chained imports wildcard can supply the sealed ancestor directory itself', () => {
  const imports = { '#x': '#inner/xt/node_modules', '#inner/*': 'e*' };
  neverCertified({ 'main.ts': 'import "#x";', 'package.json': JSON.stringify({ imports }) },
    { baseUrl: '.', paths: { 'ext/*': ['../*/pkg'] } }, '/node_modules/pkg');
});

test('failed lookups outside sealed package search roots prevent certification through chained bare imports', () => {
  const imports = { '#x': '#inner/xt', '#inner/*': 'e*/../../../outside/pkg' };
  neverCertified({ 'main.ts': 'import "#x";', 'package.json': JSON.stringify({ imports }) }, {}, '/outside/pkg.ts');
});

test('chained imports cannot normalize traversal into a sealed ancestor node_modules search', () => {
  const imports = { '#x': '#inner/xt', '#inner/*': 'e*/../../../node_modules/pkg' };
  neverCertified({ 'main.ts': 'import "#x";', 'package.json': JSON.stringify({ imports }) }, {}, '/node_modules/pkg.ts');
});

test('chained imports allow local packages and ordinary missing bare package lookups', () => {
  const imports = { '#x': '#inner/xt', '#inner/*': 'e*' };
  const verifier = createClosedVfsVerifier({ files: {
    'main.ts': 'export { n } from "#x";',
    'package.json': JSON.stringify({ imports }),
    'node_modules/ext/index.d.ts': 'export declare const n: number;',
  } });
  clean(verifier.verify({ worldId: 'A' }));
  clean(verifier.verify({ worldId: 'B' }), true);
  fails(verifier.verify({ overlay: { 'node_modules/ext/index.d.ts': null } }), 2307);
});

test('explicit_type_root_escape_before_local_fallback_never_certifies', () => {
  neverCertified({
    'main.ts': 'export {};',
    'deep/more/types/abc/marker': '',
    'deep/node_modules/pkg/index.d.ts': 'export {};',
  }, {
    typeRoots: ['types', 'deep/more/types'], types: ['abc/../../../node_modules/pkg'],
  }, '/node_modules/pkg/index.d.ts');
});

test('explicit types cannot fall back to a local package after an ancestor @types miss', () => {
  neverCertified({
    'main.ts': 'export {};',
    'node_modules/pkg/index.d.ts': 'export {};',
  }, { types: ['pkg'] }, '/node_modules/@types/pkg/index.d.ts');
});

test('source type directives cannot fall back to a local package after an ancestor @types miss', () => {
  neverCertified({
    'main.ts': '/// <reference types="pkg" />\nexport const n: number = supplied;',
    'node_modules/pkg/index.d.ts': 'declare const supplied: number;',
  }, {}, '/node_modules/@types/pkg/index.d.ts');
});

test('source type directives and bare imports cannot traverse back into sealed package roots', () => {
  const name = 'abc/../../../../node_modules/pkg';
  neverCertified({ 'main.ts': '/// <reference types="' + name + '" />' }, {}, '/node_modules/pkg/index.d.ts');
  neverCertified({ 'main.ts': 'import "' + name + '";' }, {}, '/node_modules/pkg.ts');
});

test('explicit types and typeRoots cannot escape via sealed ancestor package directories', () => {
  const source = { 'main.ts': 'export {};' };
  neverCertified(source, { types: ['../node_modules/abc'] }, '/node_modules/abc');
  neverCertified(source, { typeRoots: ['../node_modules/@types'] }, '/node_modules/@types');
  neverCertified(source, { types: ['abc/../../../../outside/pkg'] }, '/outside/pkg/index.d.ts');
  const local = createClosedVfsVerifier({
    files: { ...source, 'types/abc/index.d.ts': 'declare const n: number;' },
    compilerOptions: { typeRoots: ['./types'], types: ['abc'] },
  });
  clean(local.verify());
  clean(local.verify(), true);
  const missing = createClosedVfsVerifier({ files: source, compilerOptions: { types: ['missing'] } });
  fails(missing.verify(), 2688);
});
