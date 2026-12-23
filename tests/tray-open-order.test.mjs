import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import ts from 'typescript';

// Runs the shipped menu bar listener, launcher/dock open, project switches and thread removal (src/main.ts) without starting the full app in Node.
const source = ts.createSourceFile('main.ts', readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8'), ts.ScriptTarget.Latest, true);
function shippedSource() {
  const found = [];
  const visit = node => {
    if (ts.isVariableStatement(node) && node.declarationList.declarations.some(item => item.name.getText(source) === 'overlayOpenRequest')) found.push(node);
    if (ts.isFunctionDeclaration(node) && ['openOverlayTask', 'removeDeletedSessions', 'selectProject', 'addProject'].includes(node.name?.text)) found.push(node);
    if (ts.isIfStatement(node) && node.getText(source).includes("'tray-open-session'") && !ts.isBlock(node.thenStatement)) found.push(node);
    if (ts.isExpressionStatement(node) && ts.isCallExpression(node.expression) && node.expression.expression.getText(source) === 'mountAgentsDock') found.push(node);
    ts.forEachChild(node, visit);
  };
  visit(source);
  assert.equal(found.length, 7, 'main.ts has one shared open counter, tray-open-session listener and Agents dock mount, and each named function once');
  return stripTypeScriptTypes(found.map(node => node.getText(source)).join('\n'));
}
const code = shippedSource();

// Stands in for every app service these paths touch but the tests do not look at.
const inert = new Proxy(() => undefined, { get: (_, key) => key === 'then' ? undefined : inert, apply: () => inert });

function mount({ webMode = false, known = [], sessionId = '', subscribed = Promise.resolve(() => undefined), readyError } = {}) {
  const runs = [], reloads = [], selected = [], calls = [], warnings = [], workers = [];
  const state = {
    view: 'board', boardPanel: false, generation: 0, sessionId, sessions: known.map(id => ({ id })),
    streams: new Map(), drafts: new Map(), browserAttachments: new Map(), moodboardAttachments: new Map(),
  };
  let open, dock;
  const scope = {
    webMode, state, sessionsReload: 0, queuedOverlayTask: undefined, openingProjectForTask: undefined,
    run: work => { runs.push(work); },
    subscribe: (name, callback) => { assert.equal(name, 'tray-open-session'); open = callback; return subscribed; },
    call: async name => { calls.push(name); if (readyError) throw readyError; return name === 'add_project' ? { id: 'added' } : []; },
    listedSessions: () => state.sessions, projectTitle: project => project.id,
    mountAgentsDock: (_, deps) => { dock = deps; },
    console: { warn: (...args) => warnings.push(args) },
    reloadSessions: () => new Promise(resolve => { reloads.push(resolve); }),
    // Like openThread, takes the thread and bumps the generation before its first await.
    selectSession: async (id, focusComposer) => { selected.push([id, focusComposer]); state.sessionId = id; state.generation++; },
    clearOpenSession: () => { state.sessionId = ''; },
    ensureArchitectView: async () => ({ openWorker: async id => { workers.push(id); } }),
  };
  const names = new Proxy(scope, {
    has: (_, key) => typeof key === 'string' && (key in scope || !(key in globalThis)),
    get: (_, key) => key === Symbol.unscopables ? undefined : key in scope ? scope[key] : inert,
  });
  const shipped = new Function('names', `with (names) { ${code}\nreturn { openOverlayTask, removeDeletedSessions, selectProject, addProject }; }`)(names);
  return {
    state, scope, reloads, selected, calls, warnings, workers, open: id => open(id), settled: () => Promise.all(runs),
    overlay: event => { runs.push(shipped.openOverlayTask(event)); }, remove: ids => shipped.removeDeletedSessions(ids),
    dock: id => dock.openTask(id), selectProject: shipped.selectProject, addProject: shipped.addProject,
  };
}

test('a missing task still waiting for the task list never opens over a known task picked after it', async () => {
  const tray = mount({ known: ['B'] });
  tray.open('A');
  assert.equal(tray.reloads.length, 1, 'A waits for the task list');
  tray.open('B');
  assert.deepEqual(tray.selected, [['B', true]], 'B opens at once');
  tray.state.boardPanel = false;
  tray.state.sessions = [{ id: 'A' }, { id: 'B' }];
  tray.reloads[0]();
  await tray.settled();
  assert.deepEqual(tray.selected, [['B', true]], 'A is dropped');
  assert.equal(tray.state.boardPanel, false, 'A leaves the view alone');
});

test('a missing task waiting for the task list leaves a manual thread switch and the board alone', async () => {
  const tray = mount({ known: ['C'] });
  tray.open('A');
  assert.equal(tray.reloads.length, 1);
  tray.state.sessionId = 'C';
  tray.state.generation++;
  tray.state.sessions.push({ id: 'A' });
  tray.reloads[0]();
  await tray.settled();
  assert.deepEqual(tray.selected, []);
  assert.equal(tray.state.boardPanel, false);
});

test('a newer launcher pick supersedes a menu bar pick still waiting, whichever list arrives first', async () => {
  for (const order of [[0, 1], [1, 0]]) {
    const tray = mount();
    tray.open('A');
    tray.overlay({ sessionId: 'B' });
    assert.equal(tray.reloads.length, 2, 'both wait for the task list');
    for (const index of order) tray.reloads[index]();
    await tray.settled();
    assert.deepEqual(tray.selected, [['B', true]]);
  }
});

test('a newer menu bar pick supersedes a launcher pick still waiting, whichever list arrives first', async () => {
  for (const order of [[0, 1], [1, 0]]) {
    const tray = mount();
    tray.overlay({ sessionId: 'B' });
    tray.open('A');
    assert.equal(tray.reloads.length, 2, 'both wait for the task list');
    for (const index of order) tray.reloads[index]();
    await tray.settled();
    assert.deepEqual(tray.selected, [['A', true]]);
  }
});

test('an in-window Agents dock pick and a menu bar pick share one order, whichever list arrives first', async () => {
  for (const [first, second] of [['open', 'dock'], ['dock', 'open']]) {
    for (const order of [[0, 1], [1, 0]]) {
      const tray = mount();
      tray[first]('A');
      tray[second]('B');
      assert.equal(tray.reloads.length, 2, 'both wait for the task list');
      for (const index of order) tray.reloads[index]();
      await tray.settled();
      assert.deepEqual(tray.selected, [['B', true]], `${second} after ${first}`);
    }
  }
});

test('an in-window Agents dock pick drops an older launcher pick queued during startup', async () => {
  const tray = mount();
  tray.scope.queuedOverlayTask = { sessionId: 'A' };
  tray.dock('B');
  tray.reloads[0]();
  await tray.settled();
  assert.equal(tray.scope.queuedOverlayTask, undefined);
  assert.deepEqual(tray.selected, [['B', true]]);
});

test('choosing or opening a project with no threads cancels a waiting menu bar pick', async () => {
  for (const choose of ['selectProject', 'addProject']) {
    for (const sessionId of ['', 'C']) {
      const tray = mount({ known: ['C'], sessionId });
      tray.open('A');
      await tray[choose]('empty');
      assert.equal(tray.state.sessionId, '', 'the empty project has no thread open');
      tray.reloads[0]();
      await tray.settled();
      assert.deepEqual(tray.selected, [], choose);
      assert.equal(tray.state.boardPanel, false);
    }
  }
});

test('a menu bar pick stops an older launcher pick from opening its worker', async () => {
  const tray = mount({ known: ['A'] });
  let viewReady;
  const asked = new Promise(resolve => {
    tray.scope.ensureArchitectView = () => { resolve(); return new Promise(ready => { viewReady = ready; }); };
  });
  tray.overlay({ sessionId: 'B', workerId: 'W' });
  tray.reloads[0]();
  await asked;
  tray.open('missing'); // Still waiting for the list, so only the shared order can stop W.
  viewReady({ openWorker: async id => { tray.workers.push(id); } });
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(tray.workers, []);
  tray.reloads[1]();
  await tray.settled();
  assert.deepEqual(tray.selected, [['B', true], ['missing', true]]);
});

test('a menu bar pick drops an older launcher pick queued during startup', async () => {
  const tray = mount({ known: ['A'] });
  tray.scope.queuedOverlayTask = { sessionId: 'B' };
  tray.open(undefined);
  assert.deepEqual(tray.scope.queuedOverlayTask, { sessionId: 'B' }, 'a malformed event drops nothing');
  tray.open('A');
  await tray.settled();
  assert.equal(tray.scope.queuedOverlayTask, undefined);
});

test('deleting the open thread does not cancel a menu bar pick waiting for the task list', async () => {
  const tray = mount({ known: ['C'], sessionId: 'C' });
  tray.open('A');
  tray.remove(['C']);
  assert.equal(tray.state.sessionId, '');
  assert.equal(tray.state.generation, 1, 'the deselection bumped the generation');
  tray.reloads[0]();
  await tray.settled();
  assert.deepEqual(tray.selected, [['A', true]]);
});

test('a manual switch after the open thread was deleted still cancels the waiting menu bar pick', async () => {
  const tray = mount({ known: ['C', 'D'], sessionId: 'C' });
  tray.open('A');
  tray.remove(['C']);
  tray.state.sessionId = 'D';
  tray.state.generation++;
  tray.reloads[0]();
  await tray.settled();
  assert.deepEqual(tray.selected, []);
});

test('deleting the open thread still cancels a waiting launcher pick', async () => {
  const tray = mount({ known: ['C'], sessionId: 'C' });
  tray.overlay({ sessionId: 'B' });
  tray.remove(['C']);
  tray.reloads[0]();
  await tray.settled();
  assert.deepEqual(tray.selected, []);
});

test('a missing task with nothing picked after it opens once the task list arrives', async () => {
  const tray = mount();
  tray.open('A');
  tray.open(undefined); // A malformed event is ignored: it does not cancel A.
  tray.reloads[0]();
  await tray.settled();
  assert.deepEqual(tray.selected, [['A', true]]);
  assert.equal(tray.state.boardPanel, true);
});

test('the desktop reports its tray listener only once it is subscribed, and a browser tab never does', async () => {
  let subscribe;
  const tray = mount({ subscribed: new Promise(resolve => { subscribe = resolve; }) });
  await Promise.resolve();
  assert.deepEqual(tray.calls, []);
  subscribe(() => undefined);
  await tray.settled();
  assert.deepEqual(tray.calls, ['tray_listener_ready']);
  const web = mount({ webMode: true });
  await web.settled();
  assert.deepEqual(web.calls, []);
});

test('a rejected tray_listener_ready warns once and leaves the listener setup resolved', async () => {
  const readyError = new Error('unavailable');
  const tray = mount({ readyError });
  await tray.settled();
  assert.deepEqual(tray.calls, ['tray_listener_ready']);
  assert.equal(tray.warnings.length, 1);
  assert.match(tray.warnings[0][0], /tray/i);
  assert.equal(tray.warnings[0][1], readyError);
});
