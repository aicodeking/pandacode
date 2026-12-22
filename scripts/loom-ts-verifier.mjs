// Tier 0 checks a supplied snapshot, never a checkout. The only filesystem
// inputs are TypeScript itself and its bundled declaration files at startup.
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { createInterface } from 'node:readline';
import { pathToFileURL } from 'node:url';
import ts from 'typescript';

const sha256 = text => createHash('sha256').update(text).digest('hex');
const libDir = dirname(ts.getDefaultLibFilePath({}));
const mount = '.loom-typescript';
const libs = new Map();
for (const name of readdirSync(libDir).sort()) {
  if (!/^lib(?:\.[\w.-]+)?\.d\.ts$/.test(name)) continue;
  const text = readFileSync(join(libDir, name), 'utf8');
  libs.set(mount + '/' + name, { text, hash: sha256(text) });
}
const libHashes = Array.from(libs, ([name, file]) => [name, file.hash]);

function applyFiles(files, changes) {
  for (const [name, text] of changes instanceof Map ? changes : Object.entries(changes)) {
    if (!name || /[\\:\0]/.test(name) || name === mount || name.startsWith(mount + '/') ||
        name.split('/').some(part => !part || part === '..' || part === '.')) {
      throw new Error('Expected a project-relative file path: ' + name);
    }
    if (text === null) files.delete(name);
    else {
      if (typeof text !== 'string' || !text.isWellFormed()) throw new Error('Expected UTF-8 text for ' + name);
      files.set(name, { text, hash: sha256(text) });
    }
  }
}

// A file and a directory at the same path answer different probes. In
// particular, an absent directory can suppress a whole tree of file probes.
function snapshot(root, base, overlay) {
  const files = new Map(base);
  applyFiles(files, overlay);
  const dirs = new Map([['', { files: [], directories: [] }]]);
  function directory(name) {
    if (!dirs.has(name)) {
      if (files.has(name)) throw new Error('File is also a directory: ' + name);
      const split = name.lastIndexOf('/');
      directory(name.substring(0, split)).directories.push(name.slice(split + 1));
      dirs.set(name, { files: [], directories: [] });
    }
    return dirs.get(name);
  }
  for (const name of files.keys()) {
    const split = name.lastIndexOf('/');
    directory(name.substring(0, split)).files.push(name.slice(split + 1));
  }
  // Keep the path to our mount traversable. Otherwise TS can stop at a
  // missing parent before it probes an out-of-scope "../outside.ts".
  const ancestors = new Set();
  for (let path = root; ts.getDirectoryPath(path) !== path;) {
    const parent = ts.getDirectoryPath(path);
    ancestors.add(parent);
    dirs.set(parent, { files: [], directories: [ts.getBaseFileName(path)] });
    path = parent;
  }
  return { files, dirs, ancestors };
}

function listing(dir) {
  return sha256(JSON.stringify([dir.files.sort(), dir.directories.sort()]));
}

function matches({ reads, absentFiles, directories, absentDirectories, listings }, { files, dirs }) {
  return Object.entries(reads).every(([name, hash]) => files.get(name)?.hash === hash)
    && absentFiles.every(name => !files.has(name))
    && directories.every(name => dirs.has(name))
    && absentDirectories.every(name => !dirs.has(name))
    && Object.entries(listings).every(([name, hash]) => dirs.has(name) && listing(dirs.get(name)) === hash);
}

function compile(root, roots, options, registry, world, documents) {
  const { files, dirs, ancestors } = world;
  const reads = new Map(), listings = new Map(), directories = new Set();
  const absentFiles = new Set(), absentDirectories = new Set(), open = new Set();
  const absolute = name => ts.getNormalizedAbsolutePath(name, root);
  const prefix = ts.ensureTrailingDirectorySeparator(root);
  // TS also walks ancestors for package scopes and automatic @types. These
  // search locations are sealed empty. No other external input is certifiable.
  function relative(path) {
    const full = absolute(path);
    if (full === root) return '';
    if (full.startsWith(prefix)) return full.slice(prefix.length);
    const parent = ts.getDirectoryPath(full);
    if (!ancestors.has(full) &&
        !(ancestors.has(parent) && ['package.json', 'node_modules'].includes(ts.getBaseFileName(full))) &&
        !(full.endsWith('/node_modules/@types') && ancestors.has(ts.getDirectoryPath(parent)))) {
      open.add(full);
    }
    return full;
  }
  function read(path) {
    const name = relative(path);
    const file = files.get(name);
    if (file) reads.set(name, file.hash);
    else absentFiles.add(name);
    return file;
  }
  function directory(path, list = false) {
    const name = relative(path);
    const dir = dirs.get(name);
    if (!dir) absentDirectories.add(name);
    else {
      directories.add(name);
      if (list) listings.set(name, listing(dir));
    }
    return dir;
  }
  const key = registry.getKeyForCompilationSettings(options);
  const libLocation = prefix + mount;
  // Whitelist only pure helpers from the default host. In particular its
  // realpath, trace and environment methods must never reach ts.sys.
  const { getNewLine, createHash } = ts.createCompilerHost(options);
  const host = {
    getNewLine, createHash,
    getCurrentDirectory: () => root,
    getCanonicalFileName: path => path,
    useCaseSensitiveFileNames: () => true,
    realpath: absolute,
    getDefaultLibLocation: () => libLocation,
    getDefaultLibFileName: opts => libLocation + '/' + ts.getDefaultLibFileName(opts),
    writeFile() { throw new Error('Tier 0 is read-only'); },
    fileExists: path => !!read(path),
    readFile: path => read(path)?.text,
    directoryExists: path => !!directory(path),
    getDirectories: path => directory(path, true)?.directories.slice() ?? [],
    readDirectory: (path, extensions, excludes, includes, depth) =>
      ts.matchFiles(path, extensions, excludes, includes, true, root, depth,
        name => directory(name, true) ?? { files: [], directories: [] }, absolute),
    getSourceFile(path, language) {
      const file = read(path);
      if (!file) return undefined;
      // The registry normally updates a single version per path. Give each
      // version its own slot so switching worlds cannot replace a live tree.
      const slot = absolute(path) + '\0' + file.hash;
      const source = registry.acquireDocumentWithKey(path, slot, options, key,
        ts.ScriptSnapshot.fromString(file.text), file.hash, undefined, language);
      documents.push([slot, key, source.scriptKind, source.impliedNodeFormat]);
      return source;
    },
  };
  const rootPaths = roots.map(absolute);
  const program = ts.createProgram(rootPaths, options, host);
  // An explicit "../node_modules/foo" can stop at the same sealed empty
  // directory as automatic package discovery. Refuse the former even when
  // side-effect imports would otherwise produce no diagnostic.
  const externalDirs = new Set();
  function recordTarget(path) {
    if (path === root || path.startsWith(prefix)) return;
    while (!externalDirs.has(path)) {
      externalDirs.add(path);
      path = ts.getDirectoryPath(path);
    }
  }
  function checkPath(name, parent = root) {
    const path = ts.getNormalizedAbsolutePath(name, parent);
    if (!path.startsWith(prefix) && path !== root) {
      recordTarget(path);
      open.add(path);
    }
  }
  for (const path of rootPaths) checkPath(path);
  const patterns = options.paths && ts.tryParsePatterns(options.paths);
  const pathsBase = absolute(options.baseUrl ?? options.pathsBasePath ?? root);
  checkPath(pathsBase);
  for (const targets of Object.values(options.paths ?? {})) {
    for (const target of targets) recordTarget(ts.getNormalizedAbsolutePath(target, pathsBase));
  }
  for (const dir of [...(options.rootDirs ?? []), ...(options.typeRoots ?? [])]) checkPath(dir);
  for (const type of options.types ?? []) {
    if (ts.isExternalModuleNameRelative(type)) checkPath(type);
  }
  // Check explicit candidates even when resolution stopped at a sealed
  // ancestor. Use TS's matching rules, including exact keys before wildcards.
  const specifiers = new Set(), probes = [];
  function checkImport(name, parent) {
    if (ts.isExternalModuleNameRelative(name)) checkPath(name, parent);
    else if (options.baseUrl !== undefined) checkPath(name, pathsBase);
    const match = patterns && ts.matchPatternOrExact(patterns, name);
    if (!match) return;
    const key = typeof match === 'string' ? match : ts.patternText(match);
    const star = typeof match === 'string' ? undefined : ts.matchedText(match, name);
    for (const target of options.paths[key]) {
      checkPath(star === undefined ? target : ts.replaceFirstStar(target, star), pathsBase);
    }
  }
  // TS records candidates under missing directories without ever calling
  // fileExists. Normalize *before* allowing the sealed-empty ancestor searches.
  const sealedPackages = [...ancestors].map(dir => ts.combinePaths(dir, 'node_modules/'));
  const traversal = /(?:^|[\\/])\.\.(?:[\\/]|$)/;
  function checkResolution(result, specifier, rejectAncestorSearch = false) {
    const resolved = result.resolvedModule ?? result.resolvedTypeReferenceDirective;
    if (resolved) checkPath(resolved.resolvedFileName);
    // Only bare package discovery can search the sealed-empty ancestors.
    // TS can normalize away traversal before recording a failed lookup.
    const packageSearch = !rejectAncestorSearch && !ts.isExternalModuleNameRelative(specifier) && !traversal.test(specifier);
    for (const name of result.failedLookupLocations ?? []) {
      const path = absolute(name);
      if (path.startsWith(prefix)) continue;
      if (packageSearch && !traversal.test(name)) {
        if (sealedPackages.some(base => path.startsWith(base))) continue;
        if (ts.getBaseFileName(path) === 'package.json' && ancestors.has(ts.getDirectoryPath(path))) continue;
      }
      open.add(path);
    }
  }
  program.forEachResolvedModule((result, name) => checkResolution(result, name));
  // A source-level /// <reference types="…"/> explicitly requests a package.
  // An ancestor @types declaration would outrank a local node_modules fallback.
  program.forEachResolvedTypeReferenceDirective((result, name) => checkResolution(result, name, true));
  program.getAutomaticTypeDirectiveResolutions()?.forEach((result, name) => {
    // A later root (or secondary node_modules lookup) can resolve an explicit
    // type after an external miss. Only ordinary missing bare names with
    // default roots retain the sealed @types search and TS2688 diagnostic.
    const explicit = !!options.typeRoots || (!!options.types && !!result.resolvedTypeReferenceDirective);
    checkResolution(result, name, explicit);
  });
  for (const source of program.getSourceFiles()) {
    checkPath(source.fileName);
    const parent = ts.getDirectoryPath(source.fileName);
    const collect = literal => {
      if (!ts.isStringLiteralLike(literal)) return;
      const { text } = literal;
      if (text.startsWith('#')) specifiers.add(text);
      checkImport(text, parent);
      probes.push([text, source.fileName, program.getModeForUsageLocation(source, literal)]);
    };
    for (const literal of source.imports) collect(literal);
    for (const augmentation of source.moduleAugmentations) collect(augmentation);
    for (const stmt of source.statements) {
      if (ts.isModuleDeclaration(stmt)) collect(stmt.name);
    }
    for (const { fileName } of source.referencedFiles) checkPath(fileName, parent);
    for (const { fileName } of source.typeReferenceDirectives) {
      if (ts.isExternalModuleNameRelative(fileName)) checkPath(fileName, parent);
    }
  }
  const diagnostics = ts.getPreEmitDiagnostics(program).map(({ file, start, code, messageText }) => {
    const at = file && start !== undefined && file.getLineAndCharacterOfPosition(start);
    return {
      code, message: ts.flattenDiagnosticMessageText(messageText, '\n'),
      ...(file && { file: relative(file.fileName) }),
      ...(at && { line: at.line + 1, column: at.character + 1 }),
    };
  });
  // A missing ancestor node_modules can also suppress probes for package
  // targets. Inspect values only, including nested conditions and fallbacks.
  for (const name of reads.keys()) {
    if (ts.getBaseFileName(name) !== 'package.json') continue;
    const parent = ts.getDirectoryPath(absolute(name));
    let pkg;
    try { pkg = JSON.parse(files.get(name).text.replace(/^\uFEFF/, '')); }
    catch { open.add(absolute(name)); continue; }
    for (const field of ['main', 'module', 'types', 'typings', 'browser', 'typesVersions', 'exports', 'imports']) {
      const stack = [[pkg?.[field]]];
      // Expand actual #imports patterns as well as inspecting literal targets.
      // An exact paths key may only match after wildcard substitution.
      if (field === 'imports' && pkg?.imports && typeof pkg.imports === 'object') {
        for (const [key, value] of Object.entries(pkg.imports)) {
          const pattern = ts.tryParsePattern(key);
          if (!pattern || typeof pattern === 'string') continue;
          for (const specifier of specifiers) {
            if (!ts.isPatternMatch(pattern, specifier)) continue;
            stack.push([value, ts.matchedText(pattern, specifier)]);
          }
        }
      }
      while (stack.length) {
        const [item, star] = stack.pop();
        if (typeof item === 'string') {
          const target = star === undefined ? item : item.replaceAll('*', () => star);
          if ((field !== 'exports' && field !== 'imports') || target.startsWith('.') || ts.isRootedDiskPath(target)) {
            checkPath(target, parent);
          }
          if (!ts.isExternalModuleNameRelative(target)) checkImport(target, parent);
        } else if (item && typeof item === 'object') {
          for (const value of Object.values(item)) stack.push([value, star]);
        }
      }
    }
  }
  // Replay even unresolved imports and declaration augmentations. Let TS
  // substitute wildcards and follow conditions through every package hop.
  // Unseal only directories implied by targets, never the host filesystem.
  const probeOptions = { ...options, traceResolution: true };
  function replay(specifier, source, mode) {
    let traversed = false;
    // A nested #imports target is still unnormalized here. Its failed
    // lookups are later folded into the result for the outer specifier.
    function trace(message) {
      const search = /^Loading module '(.*)' from 'node_modules' folder, target file types:/s.exec(message);
      if (search && traversal.test(search[1])) traversed = true;
      // A wildcard can supply the directory itself. TS traces these candidates
      // before directoryExists can suppress the corresponding file probes.
      const candidate = /^Loading module as file \/ folder, candidate module location '(.*)', target file types:/s.exec(message)
        ?? /^Trying substitution '.*', candidate module location: '(.*)'\.$/s.exec(message)
        ?? /^Resolving module name '.*' relative to base url '.*' - '(.*)'\.$/s.exec(message);
      if (candidate) checkPath(candidate[1], pathsBase);
    }
    const result = ts.resolveModuleName(specifier, source, probeOptions, {
      ...host, trace,
      directoryExists: path => externalDirs.has(absolute(path)) || host.directoryExists(path),
    }, undefined, undefined, mode);
    checkResolution(result, specifier, traversed);
  }
  for (const [specifier, source, mode] of probes) {
    replay(specifier, source);
    // NodeNext may select a different condition for this particular usage.
    if (mode !== undefined) replay(specifier, source, mode);
  }
  return {
    diagnostics, openReads: [...open],
    witnesses: {
      reads: Object.fromEntries(reads), listings: Object.fromEntries(listings),
      absentFiles: [...absentFiles], directories: [...directories], absentDirectories: [...absentDirectories],
    },
  };
}

function compilerSettings(input, root) {
  // Accept compiler API enums as well as the textual options in tsconfig.json.
  let options = structuredClone(input);
  if (['target', 'module', 'moduleResolution', 'jsx'].some(name => typeof options[name] === 'string')
      || options.lib?.some(lib => !lib.endsWith('.d.ts'))) {
    const converted = ts.convertCompilerOptionsFromJson(options, root);
    if (converted.errors.length) throw new Error(ts.flattenDiagnosticMessageText(converted.errors[0].messageText, '\n'));
    options = converted.options;
  }
  if (options.noCheck) throw new Error('Tier 0 requires type checking');
  return {
    target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext,
    // Allow TypeScript to infer the matching resolver for CommonJS and NodeNext.
    moduleResolution: options.module === undefined || options.module === ts.ModuleKind.ESNext
      ? ts.ModuleResolutionKind.Bundler : undefined,
    strict: true, skipLibCheck: true,
    ...options, noEmit: true,
  };
}

/**
 * files is a complete snapshot (Map or plain object) of project-relative
 * slash-separated names. Each verify overlays the base independently. Omit
 * rootNames to check all TS sources outside node_modules. An incomplete
 * snapshot must pass closed:false and can neither consume nor issue a hit.
 */
export function createClosedVfsVerifier({ projectRoot = '/project', compilerOptions = {}, files, closed: baseClosed = true }) {
  if (typeof baseClosed !== 'boolean') throw new Error('Invalid closed flag');
  const root = ts.getNormalizedAbsolutePath(projectRoot, '/');
  const options = compilerSettings(compilerOptions, root);
  const envKey = sha256(JSON.stringify([ts.version, root, options, libHashes]));
  const base = new Map(libs);
  applyFiles(base, files);
  const registry = ts.createDocumentRegistry(true, root);
  const worlds = new Map();
  let hits = 0, misses = 0;
  function release(documents) {
    for (const args of documents) registry.releaseDocumentWithKey(...args);
  }
  function invalidate(worldId) {
    if (worldId === undefined) {
      for (const id of worlds.keys()) invalidate(id);
      return;
    }
    const old = worlds.get(worldId);
    if (worlds.delete(worldId) && ![...worlds.values()].includes(old)) release(old.documents);
  }
  function remember(id, entry) {
    if (worlds.get(id) === entry) worlds.delete(id);
    else invalidate(id);
    worlds.set(id, entry);
    if (worlds.size > 4) invalidate(worlds.keys().next().value);
  }
  function verify({ worldId = 'default', rootNames, overlay = {}, closed = baseClosed } = {}) {
    const start = performance.now();
    if (typeof worldId !== 'string' || typeof closed !== 'boolean') throw new Error('Invalid worldId or closed flag');
    closed = baseClosed && closed;
    const world = snapshot(root, base, overlay);
    const roots = rootNames ?? [...world.files.keys()].filter(name =>
      !libs.has(name) && !name.split('/').includes('node_modules') && /\.(?:[cm]?ts|tsx)$/.test(name)).sort();
    if (!Array.isArray(roots) || !roots.length) throw new Error('Expected nonempty rootNames');
    const query = JSON.stringify([envKey, roots]);
    function result(verdict, cacheHit) {
      return { ...structuredClone(verdict), envKey, cacheHit, elapsedMs: performance.now() - start };
    }
    if (closed) {
      for (const entry of worlds.values()) {
        if (entry.query === query && matches(entry.verdict.witnesses, world)) {
          hits++;
          remember(worldId, entry);
          return result(entry.verdict, true);
        }
      }
    }
    misses++;
    const documents = [];
    let checked;
    try {
      checked = compile(root, roots, options, registry, world, documents);
    } catch (error) {
      release(documents);
      // TS can exhaust its stack on cyclic package imports, even during
      // createProgram. A partial resolution can never certify a world.
      if (error instanceof RangeError && /call stack/i.test(error.message)) {
        return result({ closed: false, ok: false, diagnostics: [], openReads: ['resolution stack exhausted'] }, false);
      }
      throw error;
    }
    const certified = closed && !checked.openReads.length;
    const verdict = { ...checked, closed: certified, ok: certified && !checked.diagnostics.length };
    if (certified) remember(worldId, { query, verdict, documents });
    else release(documents);
    return result(verdict, false);
  }
  return { verify, invalidate, stats: () => ({ hits, misses, worlds: worlds.size, envKey, version: ts.version }) };
}

// NDJSON: {id,op:"verify",files,projectRoot?,compilerOptions?,worldId?,rootNames?,overlay?,closed?}
// Supplying files replaces the base. Omit files on subsequent verify requests.
// {id,op:"stats"} or {id,op:"invalidate",worldId?} (omit worldId to clear all).
async function daemon() {
  let verifier;
  for await (const line of createInterface({ input: process.stdin, crlfDelay: Infinity })) {
    let request;
    try {
      request = JSON.parse(line);
      const { id, op, files, worldId } = request;
      if (op === 'verify' && files !== undefined) verifier = createClosedVfsVerifier(request);
      else if (request.projectRoot !== undefined || request.compilerOptions !== undefined) {
        throw new Error('Supply files to change project settings');
      }
      if (!verifier) throw new Error('First verify must supply files');
      let response;
      if (op === 'verify') response = verifier.verify(request);
      else if (op === 'stats') response = verifier.stats();
      else if (op === 'invalidate') {
        verifier.invalidate(worldId);
        response = verifier.stats();
      } else throw new Error('Unknown operation');
      console.log(JSON.stringify({ id, ok: true, ...response }));
    } catch (error) {
      // A rejected replacement (including first-verify validation) must not
      // leave either the previous cache or a partial base active.
      if (request?.op === 'verify' && request.files !== undefined) verifier = null;
      console.log(JSON.stringify({ id: request?.id, ok: false, error: error.message }));
    }
  }
}

if (process.argv[2] === '--daemon' && import.meta.url === pathToFileURL(process.argv[1]).href) await daemon();
