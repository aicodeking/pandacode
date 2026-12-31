import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import ts from 'typescript';

// document-viewer renders through browser modules (motion.ts touches `document` at load),
// so its real code runs here with inert imports, as in memory-bounds.test.mjs.
function load(name, modules = {}) {
  const source = readFileSync(new URL(`../src/${name}.ts`, import.meta.url), 'utf8');
  const { outputText } = ts.transpileModule(source, { compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 } });
  const exports = {};
  new Function('exports', 'require', outputText)(exports, request => modules[request] ?? {});
  return exports;
}

const inert = {
  './dom.ts': { escape: String, icon: () => '', markdownCache: { get: () => undefined, set: () => {} }, markdownHtml: async () => '' },
  './admonitions.ts': { ADMONITIONS: {} },
  './file-links.ts': { captureFileLinkContext: () => undefined, decorateFileLinks: () => undefined, workspaceImagePath: () => undefined },
  './motion.ts': { reducedMotion: () => false, trackSegment: () => {} },
};

test('headings slug GitHub-style: lowercased, punctuation stripped, whitespace to hyphens', () => {
  const { slugifyHeading } = load('document-viewer', inert);
  for (const [text, slug] of [
    ['Getting started', 'getting-started'],
    ['Install & Setup!', 'install--setup'],
    ["What's new in 2.0?", 'whats-new-in-20'],
    ['API (v2): quick reference', 'api-v2-quick-reference'],
    ['2. Set up the CLI', '2-set-up-the-cli'],
    ['snake_case heading', 'snake_case-heading'],
    ['keep-the-dashes', 'keep-the-dashes'],
    ['A  B', 'a--b'],
    ['  Padded heading  ', 'padded-heading'],
    ['Café culture', 'café-culture'],
    ['快速开始', '快速开始'],
    ['???', 'section'],
    ['---', '---'],
    ['', 'section'],
  ]) assert.equal(slugifyHeading(text), slug, text);
});
