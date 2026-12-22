import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { mkdir, mkdtemp, readdir, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { gzipSync } from 'node:zlib';
import ts from 'typescript';

const distDir = process.env.PANDACODE_DIST_DIR
  ? pathToFileURL(`${process.env.PANDACODE_DIST_DIR.replace(/\/+$/, '')}/`)
  : new URL('../dist/', import.meta.url);

const ENV_GLOBALS = new Set(['window', 'document', 'self', 'globalThis', 'setTimeout', 'requestIdleCallback', 'requestAnimationFrame', 'queueMicrotask']);
const SCHEDULERS = new Set(['setTimeout', 'requestIdleCallback', 'requestAnimationFrame', 'queueMicrotask']);

function unwrap(node) {
  while (node && ts.isParenthesizedExpression(node)) node = node.expression;
  return node;
}

function isEnvCheck(node) {
  node = unwrap(node);
  if (!node) return false;
  if (ts.isPrefixUnaryExpression(node) && node.operator === ts.SyntaxKind.ExclamationToken) return isEnvCheck(node.operand);
  if (ts.isBinaryExpression(node)) {
    const op = node.operatorToken.kind;
    if (op === ts.SyntaxKind.AmpersandAmpersandToken || op === ts.SyntaxKind.BarBarToken) return isEnvCheck(node.left) && isEnvCheck(node.right);
    if ([
      ts.SyntaxKind.LessThanToken, ts.SyntaxKind.GreaterThanToken,
      ts.SyntaxKind.EqualsEqualsToken, ts.SyntaxKind.EqualsEqualsEqualsToken,
      ts.SyntaxKind.ExclamationEqualsToken, ts.SyntaxKind.ExclamationEqualsEqualsToken,
    ].includes(op)) return isEnvCheck(node.left) || isEnvCheck(node.right);
  }
  if (ts.isTypeOfExpression(node)) {
    let expr = node.expression;
    while (ts.isPropertyAccessExpression(expr)) expr = expr.expression;
    return ts.isIdentifier(expr) && ENV_GLOBALS.has(expr.text);
  }
  return false;
}

function mayExit(node) {
  let found = false;
  function walk(n) {
    if (!n || found || ts.isFunctionLike(n) || ts.isClassLike(n)) return;
    if (ts.isReturnStatement(n) || ts.isThrowStatement(n)) { found = true; return; }
    ts.forEachChild(n, walk);
  }
  walk(node);
  return found;
}

/** Indexes a chunk's bindings and exposes the dynamic imports reached from its top level or a called export. */
function parseStartupChunk(url, source, loadChunk = () => undefined) {
  const sf = ts.createSourceFile(url.pathname, source, ts.ScriptTarget.Latest, true);
  const staticDeps = [];
  const staticImports = new Map();
  const preloadHelpers = new Set();
  const localFns = new Map();
  const exportsMap = new Map();

  for (const st of sf.statements) {
    const specifier = st.moduleSpecifier && ts.isStringLiteral(st.moduleSpecifier) ? st.moduleSpecifier.text : undefined;
    if ((ts.isImportDeclaration(st) || ts.isExportDeclaration(st)) && specifier?.endsWith('.js')) {
      staticDeps.push(specifier);
      if (ts.isImportDeclaration(st)) {
        const clause = st.importClause;
        if (clause?.name) staticImports.set(clause.name.text, { specifier, name: 'default' });
        const bindings = clause?.namedBindings;
        if (bindings && ts.isNamespaceImport(bindings)) {
          staticImports.set(bindings.name.text, { specifier, namespace: true });
        } else if (bindings) {
          for (const el of bindings.elements) {
            staticImports.set(el.name.text, { specifier, name: (el.propertyName ?? el.name).text });
            if (/preload-helper-/.test(specifier)) preloadHelpers.add(el.name.text);
          }
        }
      }
    }
    if (ts.isExportDeclaration(st) && st.exportClause && ts.isNamedExports(st.exportClause) && (!st.moduleSpecifier || specifier?.endsWith('.js'))) {
      for (const el of st.exportClause.elements) exportsMap.set(el.name.text, { specifier, name: (el.propertyName ?? el.name).text });
    }
    if (ts.isFunctionDeclaration(st) && st.body) {
      const isDefault = st.modifiers?.some(m => m.kind === ts.SyntaxKind.DefaultKeyword);
      const name = st.name?.text ?? 'default';
      localFns.set(name, st.body);
      if (st.modifiers?.some(m => m.kind === ts.SyntaxKind.ExportKeyword)) exportsMap.set(isDefault ? 'default' : name, { name });
    }
    if (ts.isVariableStatement(st)) {
      for (const decl of st.declarationList.declarations) {
        if (ts.isIdentifier(decl.name) && decl.initializer) {
          const init = unwrap(decl.initializer);
          if (ts.isArrowFunction(init) || ts.isFunctionExpression(init)) {
            const name = decl.name.text;
            localFns.set(name, init.body);
            if (st.modifiers?.some(m => m.kind === ts.SyntaxKind.ExportKeyword)) exportsMap.set(name, { name });
          }
        }
      }
    }
    if (ts.isExportAssignment(st) && !st.isExportEquals) {
      const expr = unwrap(st.expression);
      if (ts.isIdentifier(expr)) exportsMap.set('default', { name: expr.text });
      if (ts.isArrowFunction(expr) || ts.isFunctionExpression(expr)) {
        localFns.set('default', expr.body);
        exportsMap.set('default', { name: 'default' });
      }
    }
  }

  const mergeInto = (target, other) => {
    for (const [spec, exps] of other) {
      let set = target.get(spec);
      if (!set) target.set(spec, set = new Set());
      for (const name of exps) set.add(name);
    }
  };
  const intersectMaps = (a, b) => {
    const out = new Map();
    for (const [spec, exps] of a) {
      if (!b.has(spec)) continue;
      const shared = new Set();
      for (const name of exps) if (b.get(spec).has(name)) shared.add(name);
      out.set(spec, shared);
    }
    return out;
  };
  const collectReturnedImports = node => {
    const specs = [];
    function walk(n) {
      if (!n) return;
      if (ts.isCallExpression(n) && n.expression.kind === ts.SyntaxKind.ImportKeyword) {
        const arg = n.arguments[0];
        if (arg && ts.isStringLiteral(arg)) specs.push(arg.text);
        return;
      }
      ts.forEachChild(n, walk);
    }
    walk(node);
    return specs;
  };
  const invokedPropsOnParam = fnNode => {
    if (!ts.isArrowFunction(fnNode) && !ts.isFunctionExpression(fnNode)) return [];
    const param = fnNode.parameters[0]?.name;
    if (!param || !ts.isIdentifier(param)) return [];
    const names = [];
    function walk(n) {
      if (!n) return;
      if (ts.isCallExpression(n) && ts.isPropertyAccessExpression(n.expression) && ts.isIdentifier(n.expression.expression) && n.expression.expression.text === param.text) {
        names.push(n.expression.name.text);
      }
      ts.forEachChild(n, walk);
    }
    walk(fnNode.body);
    return names;
  };
  const isSchedulerRef = (expr, aliases) => {
    expr = unwrap(expr);
    if (ts.isIdentifier(expr)) return SCHEDULERS.has(expr.text) || aliases.has(expr.text);
    if (ts.isPropertyAccessExpression(expr) && SCHEDULERS.has(expr.name.text)) {
      return ts.isIdentifier(expr.expression) && (expr.expression.text === 'window' || expr.expression.text === 'globalThis' || expr.expression.text === 'self');
    }
    return false;
  };

  function collectCall(name, activeFns, aliases, property) {
    const binding = staticImports.get(name);
    if (binding && Boolean(binding.namespace) === (property !== undefined)) {
      return loadChunk(new URL(binding.specifier, url))?.collectExport(property ?? binding.name, activeFns) ?? new Map();
    }
    const body = localFns.get(name);
    if (property !== undefined || !body || activeFns.has(body)) return new Map();
    return collectEager(body, new Set(activeFns).add(body), aliases);
  }

  function collectExport(name, activeFns = new Set()) {
    const binding = exportsMap.get(name);
    if (!binding || activeFns.has(binding)) return new Map();
    // Binding and body identities distinguish identically named helpers in different chunks and break cycles.
    const next = new Set(activeFns).add(binding);
    if (binding.specifier) {
      return loadChunk(new URL(binding.specifier, url))?.collectExport(binding.name, next) ?? new Map();
    }
    return collectCall(binding.name, next);
  }

  function collectEager(node, activeFns, inheritedAliases = new Set()) {
    const found = new Map();
    const record = (spec, exps = []) => {
      if (!spec.endsWith('.js')) return;
      spec = new URL(spec, url).href;
      let set = found.get(spec);
      if (!set) found.set(spec, set = new Set());
      for (const name of exps) set.add(name);
    };
    function walkBlock(stmts, aliases) {
      const localAliases = new Set(aliases);
      for (const st of stmts) {
        if (ts.isImportDeclaration(st) || ts.isExportDeclaration(st)) continue;
        if (ts.isVariableStatement(st)) {
          for (const decl of st.declarationList.declarations) {
            if (ts.isIdentifier(decl.name) && decl.initializer && isSchedulerRef(decl.initializer, localAliases)) {
              localAliases.add(decl.name.text);
            }
          }
        }
        walk(st, localAliases);
        if (mayExit(st)) break;
      }
    }

    function walk(n, aliases) {
      if (!n) return;
      if (ts.isFunctionDeclaration(n) || ts.isClassDeclaration(n) || ts.isArrowFunction(n) || ts.isFunctionExpression(n)) return;
      if (ts.isBlock(n)) { walkBlock(n.statements, aliases); return; }
      if (ts.isIfStatement(n)) {
        walk(n.expression, aliases);
        if (isEnvCheck(n.expression)) { walk(n.thenStatement, aliases); return; }
        if (n.elseStatement) {
          mergeInto(found, intersectMaps(collectEager(n.thenStatement, activeFns, aliases), collectEager(n.elseStatement, activeFns, aliases)));
        }
        return;
      }
      if (ts.isConditionalExpression(n)) {
        walk(n.condition, aliases);
        if (isEnvCheck(n.condition)) { walk(n.whenTrue, aliases); return; }
        mergeInto(found, intersectMaps(collectEager(n.whenTrue, activeFns, aliases), collectEager(n.whenFalse, activeFns, aliases)));
        return;
      }
      if (ts.isBinaryExpression(n)) {
        const op = n.operatorToken.kind;
        if (op === ts.SyntaxKind.AmpersandAmpersandToken || op === ts.SyntaxKind.BarBarToken) {
          walk(n.left, aliases);
          if (op === ts.SyntaxKind.AmpersandAmpersandToken && isEnvCheck(n.left)) walk(n.right, aliases);
          return;
        }
        if (op === ts.SyntaxKind.QuestionQuestionEqualsToken) {
          walk(n.left, aliases);
          walk(n.right, aliases);
          return;
        }
      }
      if (ts.isNewExpression(n) && ts.isIdentifier(n.expression) && n.expression.text === 'Promise') {
        const exec = unwrap(n.arguments?.[0]);
        if (exec && (ts.isArrowFunction(exec) || ts.isFunctionExpression(exec))) walk(exec.body, aliases);
        return;
      }
      if (ts.isCallExpression(n)) {
        if (n.expression.kind === ts.SyntaxKind.ImportKeyword) {
          const arg = n.arguments[0];
          if (arg && ts.isStringLiteral(arg)) record(arg.text);
          return;
        }
        const callee = unwrap(n.expression);
        if (ts.isArrowFunction(callee) || ts.isFunctionExpression(callee)) {
          walk(callee.body, aliases);
          for (const arg of n.arguments) walk(arg, aliases);
          return;
        }
        if (ts.isIdentifier(callee) && preloadHelpers.has(callee.text)) {
          const loader = unwrap(n.arguments[0]);
          if (loader && (ts.isArrowFunction(loader) || ts.isFunctionExpression(loader))) walk(loader.body, aliases);
          return;
        }
        if (isSchedulerRef(callee, aliases)) {
          const cb = unwrap(n.arguments[0]);
          if (cb && (ts.isArrowFunction(cb) || ts.isFunctionExpression(cb))) walk(cb.body, aliases);
          else if (cb && ts.isIdentifier(cb)) mergeInto(found, collectCall(cb.text, activeFns, aliases));
          return;
        }
        if (ts.isPropertyAccessExpression(callee) && (callee.name.text === 'then' || callee.name.text === 'finally')) {
          walk(callee.expression, aliases);
          const upstream = collectReturnedImports(callee.expression);
          const cb = unwrap(n.arguments[0]);
          if (cb && (ts.isArrowFunction(cb) || ts.isFunctionExpression(cb))) {
            if (upstream.length) {
              const props = invokedPropsOnParam(cb);
              for (const spec of upstream) record(spec, props);
            }
            walk(cb.body, aliases);
          } else if (cb && ts.isIdentifier(cb)) {
            mergeInto(found, collectCall(cb.text, activeFns, aliases));
          }
          return;
        }
        if (ts.isIdentifier(callee)) {
          for (const arg of n.arguments) walk(arg, aliases);
          mergeInto(found, collectCall(callee.text, activeFns, aliases));
          return;
        }
        if (ts.isPropertyAccessExpression(callee) && ts.isIdentifier(callee.expression) && staticImports.get(callee.expression.text)?.namespace) {
          for (const arg of n.arguments) walk(arg, aliases);
          mergeInto(found, collectCall(callee.expression.text, activeFns, aliases, callee.name.text));
          return;
        }
      }
      ts.forEachChild(n, child => walk(child, aliases));
    }

    if (ts.isSourceFile(node)) walkBlock(node.statements, inheritedAliases);
    else walk(node, inheritedAliases);
    return found;
  }

  function collectStartup(first, entryExports) {
    const dynamicDeps = first ? collectEager(sf, new Set()) : new Map();
    for (const exp of entryExports) mergeInto(dynamicDeps, collectExport(exp));
    return dynamicDeps;
  }
  return { staticDeps, collectStartup, collectExport };
}

test('startup chunk analyzer catches unconditional dynamic imports while keeping lazy loaders out', () => {
  const sample = `
    import { _ as preload } from './preload-helper-abc.js';
    const memo = fn => { let p; return () => p ??= fn(); };
    const lazyPreview = memo(() => preload(() => import('./preview-1.js'), []));
    function onClick() { return import('./settings-1.js'); }
    isWeb && preload(() => import('./web-bridge-1.js'), []);
    void import('./direct-1.js');
    Promise.resolve().then(() => preload(() => import('./enriched-markdown-1.js'), [])).then(m => m.parseMarkdown(''));
    (() => import('./iife-1.js'))();
    function warm() { load(); }
    function load() { return preload(() => import('./timer-1.js'), []); }
    if (typeof window < 'u' && typeof document < 'u' && typeof window.setTimeout == 'function') {
      const idle = window.requestIdleCallback;
      window.setTimeout(() => { idle ? idle(warm, { timeout: 1000 }) : warm(); }, 150);
    }
  `;
  const sampleUrl = new URL('sample.js', import.meta.url);
  const { staticDeps, collectStartup } = parseStartupChunk(sampleUrl, sample);
  const dynamicDeps = collectStartup(true, []);
  assert.deepEqual(staticDeps, ['./preload-helper-abc.js']);
  assert.deepEqual([...dynamicDeps.keys()].sort(), ['direct-1.js', 'enriched-markdown-1.js', 'iife-1.js', 'timer-1.js'].map(file => new URL(file, sampleUrl).href));
  assert.deepEqual([...dynamicDeps.get(new URL('enriched-markdown-1.js', sampleUrl).href)], ['parseMarkdown']);
});

test('production entry stays below the 80 KiB compressed startup budget', async () => {
  const html = await readFile(new URL('index.html', distDir), 'utf8');
  const entry = html.match(/<script[^>]+src="([^"]+)"/);
  assert.ok(entry, 'built entry script exists');
  const source = await readFile(new URL(entry[1].slice(1), distDir));
  assert.ok(gzipSync(source).length < 80 * 1024, 'initial JavaScript must stay under 80 KiB gzip');
  assert.ok(!html.includes('cdn.'), 'no third-party runtime scripts');
});

test('production entry does not eagerly initialize a terminal or a local HTTP server', async () => {
  const html = await readFile(new URL('index.html', distDir), 'utf8');
  assert.ok(!/<link[^>]+modulepreload[^>]+(?:xterm|terminal|enriched-markdown|md4c)/.test(html));
  const config = JSON.parse(await readFile(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'));
  assert.equal(config.build.frontendDist, '../dist');
  assert.equal(config.app.windows.length, 1);
  assert.ok(config.app.security.csp.includes("script-src 'self'"));
  // WebAssembly (the Markdown parser) may compile; JavaScript eval stays blocked.
  assert.match(config.app.security.csp, /script-src 'self' 'wasm-unsafe-eval';/);
  assert.doesNotMatch(config.app.security.csp, /(^|\s)'unsafe-eval'/);
});

test('computer use test seams stay out of production chunks', async () => {
  // main.ts sets them only under `import.meta.env.DEV && preview` (tests/computer-use-helpers.ts).
  const assets = new URL('assets/', distDir);
  const files = (await readdir(assets)).filter(file => file.endsWith('.js'));
  const leaked = [];
  for (const file of files) if (/__loadComputerUi|__computerUiArmed/.test(await readFile(new URL(file, assets), 'utf8'))) leaked.push(file);
  assert.deepEqual(leaked, []);
});

test('file icon chunk is not loaded or preloaded by the entry', async () => {
  const html = await readFile(new URL('index.html', distDir), 'utf8');
  const entry = html.match(/<script[^>]+src="([^"]+)"/)[1];
  const source = await readFile(new URL(entry.slice(1), distDir), 'utf8');
  assert.ok(!/file-icons/.test(html), 'index.html must not preload the icon chunk');
  assert.ok(!/^\s*import[^;]*file-icons/m.test(source), 'entry must not statically import the icon chunk');
});

function collectStartupGraph(startUrl) {
  const chunks = new Map();
  const seenExports = new Map();
  let bytes = 0;

  function loadChunk(url) {
    let chunk = chunks.get(url.href);
    if (!chunk) {
      const source = readFileSync(url);
      chunk = { ...parseStartupChunk(url, source.toString('utf8'), loadChunk), bytes: gzipSync(source).length };
      chunks.set(url.href, chunk);
    }
    return chunk;
  }

  function visit(url, entryExports = new Set()) {
    let seen = seenExports.get(url.href);
    const first = !seen;
    if (first) {
      seen = new Set();
      seenExports.set(url.href, seen);
    }
    const freshExports = new Set([...entryExports].filter(name => !seen.has(name)));
    if (!first && !freshExports.size) return;
    for (const name of freshExports) seen.add(name);
    const { staticDeps, collectStartup, bytes: chunkBytes } = loadChunk(url);
    if (first) {
      bytes += chunkBytes;
      for (const spec of staticDeps) visit(new URL(spec, url));
    }
    for (const [href, exps] of collectStartup(first, freshExports)) {
      visit(new URL(href), exps);
    }
  }
  visit(startUrl);
  return { seen: new Set(seenExports.keys()), bytes };
}

function assertLazyStartupChunks(seen) {
  const lazyChunk = /\/(?:terminal|pdf|xlsx|docx-preview|file-icons|simulator-3d|enriched-markdown|md4c)-[\w-]+\.js$/;
  assert.deepEqual([...seen].filter(url => lazyChunk.test(url)), [], 'workspace startup graph must leave heavy features and Markdown parser lazy');
}

test('startup guard rejects eager calls to static helpers and allows event-gated calls', async t => {
  const dir = await mkdtemp(join(tmpdir(), 'pandacode-startup-'));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const entry = join(dir, 'entry.js');
  const imports = `import { boot as start } from './helper.js';`;
  await writeFile(join(dir, 'helper.js'), `export function boot() { return import('./enriched-markdown-fixture.js'); }`);
  await writeFile(join(dir, 'enriched-markdown-fixture.js'), 'export {};');

  await writeFile(entry, `${imports} document.addEventListener('click', () => start());`);
  const deferred = collectStartupGraph(pathToFileURL(entry));
  assert.doesNotThrow(() => assertLazyStartupChunks(deferred.seen));

  for (const call of ['start();', 'function initialize() { start(); } initialize();']) {
    await writeFile(entry, `${imports} ${call}`);
    const eager = collectStartupGraph(pathToFileURL(entry));
    assert.throws(() => assertLazyStartupChunks(eager.seen), /startup graph must leave heavy features/);
  }

  // Follow a second chunk with the same export name, even when it calls back into the first chunk.
  await mkdir(join(dir, 'nested'));
  await writeFile(join(dir, 'helper.js'), `
    import { boot as next } from './nested/helper.js';
    export function boot() { return next(); }
  `);
  await writeFile(join(dir, 'nested/helper.js'), `
    import { boot as previous } from '../helper.js';
    export const boot = () => { void import('../enriched-markdown-fixture.js'); previous(); };
  `);
  const recursive = collectStartupGraph(pathToFileURL(entry));
  assert.throws(() => assertLazyStartupChunks(recursive.seen), /startup graph must leave heavy features/);
});

test('workspace startup leaves optional composer controls to post-paint work', async () => {
  const controls = /^(loadComposerControls|loadCouncil|loadTokenSaver|loadWorktrees)$/;
  const chunks = /^\.\/(council-panel|token-saver-panel|worktrees)(\.ts)?$/;
  for (const file of ['startup-coordination.ts', 'main.ts']) {
    const source = await readFile(new URL(`../src/${file}`, import.meta.url), 'utf8');
    const root = ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true);
    function visit(node, afterPaint = false) {
      if (ts.isCallExpression(node)) {
        const callee = node.expression;
        const name = ts.isPropertyAccessExpression(callee) ? callee.name.getText(root) : callee.getText(root);
        const featureImport = callee.kind === ts.SyntaxKind.ImportKeyword
          && node.arguments[0] && ts.isStringLiteral(node.arguments[0]) && chunks.test(node.arguments[0].text);
        if (controls.test(name) || featureImport) {
          assert.ok(afterPaint, `${file}: ${node.getText(root)} belongs in afterBootPaint, outside workspace readiness`);
        }
        if (name === 'afterBootPaint') {
          for (const arg of node.arguments) visit(arg, ts.isArrowFunction(arg) || ts.isFunctionExpression(arg));
          return;
        }
      }
      ts.forEachChild(node, child => visit(child, afterPaint));
    }
    visit(root);
  }
});

test('the immediate workspace JavaScript stays under 435 KiB gzip and leaves heavy chunks lazy', async t => {
  const html = await readFile(new URL('index.html', distDir), 'utf8');
  const entry = html.match(/<script[^>]+src="([^"]+)"/)?.[1];
  assert.ok(entry, 'built entry script exists');
  const entryUrl = new URL(entry.slice(1), distDir);
  const loader = ts.createSourceFile(entryUrl.pathname, await readFile(entryUrl, 'utf8'), ts.ScriptTarget.Latest);
  const workspaceImports = [];
  function findWorkspace(node) {
    if (ts.isCallExpression(node) && node.expression.kind === ts.SyntaxKind.ImportKeyword) {
      const path = node.arguments[0];
      if (path && ts.isStringLiteral(path) && /^\.\/main-[\w-]+\.js$/.test(path.text)) workspaceImports.push(path.text);
    }
    ts.forEachChild(node, findWorkspace);
  }
  findWorkspace(loader);
  assert.equal(workspaceImports.length, 1, 'entry must dynamically import one workspace main chunk');

  assertLazyStartupChunks(collectStartupGraph(entryUrl).seen);
  const { seen, bytes } = collectStartupGraph(new URL(workspaceImports[0], entryUrl));
  assertLazyStartupChunks(seen);
  const sceneNames = ['alpine', 'aurora', 'dunes', 'lagoon', 'nebula', 'ocean', 'rain', 'sky'];
  // Match Vite's hashed names without mistaking the aurora-x theme for the aurora scene.
  const sceneChunk = new RegExp(`^(${sceneNames.join('|')})-[\\w-]{8}\\.js$`);
  const sceneFiles = (await readdir(new URL('assets/', distDir))).filter(file => sceneChunk.test(file));
  assert.deepEqual(sceneFiles.map(file => file.match(sceneChunk)[1]).sort(), sceneNames, 'every shader has its own emitted chunk');
  assert.deepEqual(sceneFiles.filter(file => seen.has(new URL(`assets/${file}`, distDir).href)), [], 'workspace startup graph must leave scene shaders lazy');
  // Feature modules main.ts loads on demand (computer-ui: only once computer use is on or an event asks; app-mention-search and tool-trace-computer: on first use): each is its own chunk
  // (a static import from main.ts would fold it back into the workspace chunk) and none is in the startup graph.
  const features = ['app-mention-search', 'btw-panel', 'command-center', 'computer-ui', 'council-panel', 'crash-recovery', 'github', 'github-pull', 'machine-orchestration', 'schedules-thread', 'search-panel', 'sky-window', 'terminal-panel', 'token-saver-panel', 'tool-trace-computer', 'voice-dictation', 'worktrees'];
  const featureChunk = new RegExp(`^(${features.join('|')})-[\\w-]{8}\\.js$`);
  const featureFiles = (await readdir(new URL('assets/', distDir))).filter(file => featureChunk.test(file));
  assert.deepEqual([...new Set(featureFiles.map(file => file.match(featureChunk)[1]))].sort(), features, 'every lazy feature module has its own emitted chunk');
  assert.deepEqual(featureFiles.filter(file => seen.has(new URL(`assets/${file}`, distDir).href)), [], 'workspace startup graph must leave feature modules lazy');
  t.diagnostic(`${seen.size} workspace JavaScript chunks, ${bytes} bytes gzip`);
  assert.ok(seen.size <= 21, `workspace JavaScript uses ${seen.size} chunks (limit 21)`);
  // 431 KiB: the composer-docked agent questions and approvals added ~0.55 KiB eager (upstream had 8 B of headroom at 430).
  // +2 KiB: native computer use added the queue/steer origin and outcome tallies, which must load eagerly.
  // +2 KiB: multi-folder workspaces keep the folder picker and per-repository changes eager.
  const limit = 435 * 1024;
  assert.ok(bytes < limit, `workspace JavaScript totals ${bytes} bytes gzip (limit ${limit})`);
});
