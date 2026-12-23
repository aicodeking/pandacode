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
    if (ts.isVariableStatement(node) && node.declarationList.declarations.some(item => ['overlayOpenRequest', 'sessionsReload', 'sessionsLoading', 'reconcileNextSessionsLoad'].includes(item.name.getText(source)))) found.push(node);
    if (ts.isFunctionDeclaration(node) && ['openPickedSession', 'openOverlayTask', 'removeDeletedSessions', 'selectProject', 'addProject', 'taskOf', 'session', 'selectSession', 'openThread', 'clearOpenSession', 'reloadSessions', 'loadSessions', 'openStartupWorkspace'].includes(node.name?.text)) found.push(node);
    if (ts.isIfStatement(node) && node.getText(source).includes("'tray-open-session'") && !ts.isBlock(node.thenStatement)) found.push(node);
    if (ts.isExpressionStatement(node) && ts.isCallExpression(node.expression) && node.expression.expression.getText(source) === 'mountAgentsDock') found.push(node);
    if (ts.isVariableDeclaration(node) && node.initializer?.getText(source).startsWith("subscribe('overlay-open-task'")) found.push(node.initializer);
    ts.forEachChild(node, visit);
  };
  visit(source);
  assert.equal(found.length, 20, 'main.ts has one shared open counter, tray-open-session listener and Agents dock mount, and each named function once');
  return stripTypeScriptTypes(found.map(node => node.getText(source)).join(';\n'));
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
  Object.assign(state.drafts, { flush() {}, reclaimAll() {} });
  const lists = [Promise.withResolvers(), Promise.withResolvers()];
  let open, dock, queue;
  const started = Promise.withResolvers(), resume = Promise.withResolvers();
  const scope = {
    webMode, state, deletedSessions: new Set(), configuringSessions: new Set(), pendingPromptActivity: new Map(),
    CSS: { escape: id => id }, snapDockDuring: work => work(), isPendingDraft: () => false, takeBootThread: () => undefined,
    threadPages: new Map(), withMirrorPrompt: (_, messages) => messages, queueOf: () => [], providersKnown: false, TASK_DESCRIPTION_PREVIEW_LENGTH: 100,
    nextFrame: async () => {}, afterNextPaint: async () => {}, fileIconsReady: Promise.resolve(), preview: false, pendingDeepLink: undefined, overlayReady: false,
    refreshInspector: async () => {},
    openThreadRead: async id => { selected.push(id); return { task: { id }, page: { messages: [] } }; },
    queuedOverlayTask: undefined, openingProjectForTask: undefined,
    run: work => { runs.push(work); },
    subscribe: (name, callback) => { if (name === 'overlay-open-task') { queue = callback; return; } assert.equal(name, 'tray-open-session'); open = callback; return subscribed; },
    call: async name => {
      if (name === 'list_sessions') {
        const list = lists[reloads.length];
        assert.ok(list, 'unexpected extra list request');
        reloads.push(list);
        return list.promise;
      }
      calls.push(name);
      if (readyError) throw readyError;
      return name === 'add_project' ? { id: 'added' } : [];
    },
    listedSessions: () => state.sessions, projectTitle: project => project.id,
    mountAgentsDock: (_, deps) => { dock = deps; },
    console: { warn: (...args) => warnings.push(args) },
    ensureArchitectView: async () => ({ openWorker: async id => { workers.push(id); } }),
  };
  const names = new Proxy(scope, {
    has: (_, key) => typeof key === 'string' && (key in scope || !(key in globalThis)),
    get: (_, key) => key === Symbol.unscopables ? undefined : key in scope ? scope[key] : inert,
  });
  const shipped = new Function('names', `with (names) { ${code}\nreturn { reloadSessions, selectSession, openStartupWorkspace, openOverlayTask, removeDeletedSessions, selectProject, addProject }; }`)(names);
  return {
    list: (index, ...ids) => lists[index].resolve(ids.map(id => ({ id }))),
    changed: shipped.reloadSessions, manual: shipped.selectSession, queue,
    start: async () => {
      scope.refreshInspector = () => { started.resolve(); return resume.promise; };
      runs.push(shipped.openStartupWorkspace());
      await started.promise;
      scope.refreshInspector = async () => {};
    },
    replay: resume.resolve,
    state, scope, reloads, selected, calls, warnings, workers, open: id => open(id), settled: () => Promise.all(runs),
    launcher: id => runs.push(shipped.openOverlayTask({ sessionId: id })), overlay: shipped.openOverlayTask, remove: ids => shipped.removeDeletedSessions(ids),
    dock: id => dock.openTask(id), selectProject: shipped.selectProject, addProject: shipped.addProject,
  };
}

test('a missing task still waiting for the task list never opens over a known task picked after it', async () => {
  const tray = mount({ known: ['B'] });
  tray.open('A');
  assert.equal(tray.reloads.length, 1, 'A waits for the task list');
  tray.open('B');
  assert.deepEqual(tray.selected, ['B'], 'B opens at once');
  tray.state.boardPanel = false;
  tray.list(0, 'A', 'B', 'D');
  await tray.settled();
  assert.deepEqual(tray.selected, ['B'], 'A is dropped');
  assert.equal(tray.state.boardPanel, false, 'A leaves the view alone');
});

test('a missing task waiting for the task list leaves a manual thread switch and the board alone', async () => {
  const tray = mount({ known: ['C'] });
  tray.open('A');
  assert.equal(tray.reloads.length, 1);
  await tray.manual('C');
  tray.state.boardPanel = false;
  tray.list(0, 'A', 'B', 'D');
  await tray.settled();
  assert.deepEqual(tray.selected, ['C']);
  assert.equal(tray.state.boardPanel, false);
});

for (const other of ['dock', 'launcher']) {
  for (const [first, second] of [['open', other], [other, 'open']]) {
    test(`${second} supersedes ${first} while their listings are serialized`, async () => {
      const tray = mount();
      tray[first]('A');
      tray[second]('B');
      assert.equal(tray.reloads.length, 1, 'the second listing waits for the first');
      tray.list(0, 'A');
      tray.list(1, 'A', 'B');
      await tray.settled();
      assert.equal(tray.reloads.length, 2);
      assert.deepEqual(tray.selected, ['B']);
    });
  }
}

test('an in-window Agents dock pick drops an older launcher pick queued during startup', async () => {
  const tray = mount();
  tray.queue({ sessionId: 'A' });
  tray.dock('B');
  tray.list(0, 'A', 'B', 'D');
  await tray.settled();
  assert.equal(tray.scope.queuedOverlayTask, undefined);
  assert.deepEqual(tray.selected, ['B']);
});

test('choosing or opening a project with no threads cancels a waiting menu bar pick', async () => {
  for (const choose of ['selectProject', 'addProject']) {
    for (const sessionId of ['', 'C']) {
      const tray = mount({ known: ['C'], sessionId });
      tray.open('A');
      await tray[choose]('empty');
      assert.equal(tray.state.sessionId, '', 'the empty project has no thread open');
      tray.list(0, 'A', 'B', 'D');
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
  const opening = tray.overlay({ sessionId: 'B', workerId: 'W' });
  tray.list(0, 'A', 'B', 'D');
  await asked;
  tray.open('missing'); // Still waiting for the list, so only the shared order can stop W.
  viewReady({ openWorker: async id => { tray.workers.push(id); } });
  await opening;
  assert.deepEqual(tray.workers, []);
  tray.list(1, 'missing');
  await tray.settled();
  assert.deepEqual(tray.selected, ['B', 'missing']);
});

test('a menu bar pick drops an older launcher pick queued during startup', async () => {
  const tray = mount({ known: ['A'] });
  tray.queue({ sessionId: 'B' });
  tray.open(undefined);
  assert.deepEqual(tray.scope.queuedOverlayTask, { sessionId: 'B' }, 'a malformed event drops nothing');
  tray.open('A');
  await tray.settled();
  assert.equal(tray.scope.queuedOverlayTask, undefined);
});

for (const newer of ['none', 'manual', 'deleted']) {
  test(`a menu bar pick survives an invalidated list and sessions-changed (newer action: ${newer})`, async () => {
    const tray = mount({ known: ['C', 'D'], sessionId: 'C' });
    tray.open('A');
    tray.remove(['C']);
    assert.equal(tray.state.sessionId, '');
    assert.equal(tray.state.generation, 1);
    if (newer === 'manual') await tray.manual('D');
    if (newer === 'deleted') tray.remove(['A']);
    const changed = tray.changed();
    tray.list(0, 'A', 'C', 'D');
    tray.list(1, 'A', 'D');
    await Promise.all([changed, tray.settled()]);
    assert.equal(tray.reloads.length, 2);
    assert.equal(tray.state.sessionId, newer === 'manual' ? 'D' : newer === 'deleted' ? '' : 'A');
    assert.equal(tray.state.boardPanel, newer !== 'deleted');
  });
}

test('a discarded menu bar listing retries once if no change event supplied a replacement', async () => {
  const tray = mount({ known: ['C'], sessionId: 'C' });
  tray.open('A');
  tray.remove(['C']);
  tray.list(0, 'C', 'A');
  tray.list(1, 'A');
  await tray.settled();
  assert.equal(tray.state.sessionId, 'A');
  assert.equal(tray.reloads.length, 2);
});

test('a valid list missing the requested task ends the request without changing the board', async () => {
  const tray = mount();
  tray.open('A');
  tray.list(0);
  await tray.settled();
  assert.equal(tray.reloads.length, 1);
  assert.equal(tray.state.boardPanel, false);
});

for (const manual of ['selectProject', 'manual']) {
  for (const pickLast of [false, true]) {
    test(`startup replay respects ${manual} with the launcher pick ${pickLast ? 'after' : 'before'} it`, async () => {
      const tray = mount({ known: ['D'] });
      await tray.start();
      if (!pickLast) tray.queue({ sessionId: 'A' });
      await tray[manual](manual === 'manual' ? 'D' : 'empty');
      if (pickLast) tray.queue({ sessionId: 'A' });
      tray.list(0, 'A', 'D');
      tray.replay();
      await tray.settled();
      assert.equal(tray.state.sessionId, pickLast ? 'A' : manual === 'manual' ? 'D' : '');
    });
  }
}

test('deleting a manually opened thread does not revive an older menu bar pick', async () => {
  const tray = mount({ known: ['D'] });
  tray.open('A');
  await tray.manual('D');
  tray.remove(['D']);
  tray.list(0, 'A', 'D');
  tray.list(1, 'A');
  await tray.settled();
  assert.deepEqual(tray.selected, ['D']);
  assert.equal(tray.reloads.length, 1);
});

for (const pick of ['dock', 'launcher']) {
  test(`deleting the open thread preserves a waiting ${pick} pick`, async () => {
    const tray = mount({ known: pick === 'dock' ? ['C', 'B'] : ['C'], sessionId: 'C' });
    tray[pick]('B');
    tray.remove(['C']);
    tray.list(0, 'A', 'B', 'D');
    tray.list(1, 'A', 'B', 'D');
    await tray.settled();
    assert.deepEqual(tray.selected, ['B']);
  });

  test(`deleting the ${pick} target cancels its selection and leaves the board alone`, async () => {
    const tray = mount({ known: ['C', 'B'], sessionId: 'C' });
    tray[pick]('B');
    tray.remove(['B']);
    tray.list(0, 'B', 'C');
    await tray.settled();
    assert.deepEqual(tray.selected, []);
    assert.equal(tray.state.boardPanel, false);
  });
}

test('a missing task with nothing picked after it opens once the task list arrives', async () => {
  const tray = mount();
  tray.open('A');
  tray.open(undefined); // A malformed event is ignored: it does not cancel A.
  tray.list(0, 'A', 'B', 'D');
  await tray.settled();
  assert.deepEqual(tray.selected, ['A']);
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
