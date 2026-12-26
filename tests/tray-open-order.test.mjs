import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import ts from 'typescript';
import { controller, settle } from './voice-dictation-harness.mjs';

// Runs the shipped menu bar listener, launcher/dock open, project switches and thread removal (src/main.ts) without starting the full app in Node.
const source = ts.createSourceFile('main.ts', readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8'), ts.ScriptTarget.Latest, true);
function shippedSource(extra = []) {
  const found = [];
  const visit = node => {
    if (ts.isVariableStatement(node) && node.declarationList.declarations.some(item => ['startingBoardTasks', 'fileExplorer', 'overlayOpenRequest', 'openTurns', 'sessionsReload', 'sessionsLoading', 'reconcileNextSessionsLoad', ...(node.parent === source ? extra : [])].includes(item.name.getText(source)))) found.push(node);
    if (ts.isFunctionDeclaration(node) && ['saveBoardTaskForm', 'startBoardTask', 'refuseOpen', 'holdOpen', 'renewTurn', 'openTrayPick', 'superseded', 'openPickedSession', 'openOverlayTask', 'removeDeletedSessions', 'selectProject', 'addProject', 'taskOf', 'session', 'selectSession', 'openThread', 'clearOpenSession', 'reloadSessions', 'loadSessions', 'openStartupWorkspace', 'beginOpen', 'botsOptions', 'changeTaskProject', 'createTask', 'startTask', 'pressCreation', 'showCreationBusy', 'selectPendingDraft', 'forkAtMessage', 'editAtMessage', 'newChat', 'createChat', 'performAgentUiAction', 'openBot', 'openBotThread', 'markOpened', 'endOpen', 'settleOpen', 'takeTurn', 'openOrHold', 'holdPress', 'showAddedProject', 'openSharedChannel', 'activateSharedChannel', 'closeSharedChannel', 'sharedChannelUi', ...extra].includes(node.name?.text)) found.push(node);
    if (ts.isIfStatement(node) && node.getText(source).includes("'tray-open-session'") && !ts.isBlock(node.thenStatement)) found.push(node);
    if (ts.isExpressionStatement(node) && ts.isCallExpression(node.expression) && node.expression.expression.getText(source) === 'mountAgentsDock') found.push(node);
    if (ts.isVariableDeclaration(node) && node.initializer?.getText(source).startsWith("subscribe('overlay-open-task'")) found.push(node.initializer);
    ts.forEachChild(node, visit);
  };
  visit(source);
  assert.equal(found.length - extra.length, 56, 'main.ts has one shared open counter, tray-open-session listener and Agents dock mount, and each named function once');
  return stripTypeScriptTypes(found.map(node => node.getText(source)).join(';\n'));
}
const code = shippedSource();
// The same with leaving, discarding and handing over a New task draft, which the other tests leave out.
const draftCode = shippedSource(['planningTasks', 'bindPendingDraft', 'releasePlaceholder', 'leaveDraft', 'discardDraft', 'draftKept']);
// The same with Enter waiting for the draft's session.
const enterCode = shippedSource(['planningTasks', 'bindPendingDraft', 'releasePlaceholder', 'leaveDraft', 'discardDraft', 'draftKept', 'sendDraft', 'intentHolds', 'sendIntent', 'composerItems', 'takeDraftFallbacks', 'inheritedFallbacks', 'finishDraftWait']);

// Stands in for every app service these paths touch but the tests do not look at.
const inert = new Proxy(() => undefined, { get: (_, key) => key === 'then' ? undefined : inert, apply: () => inert });

function mount({ webMode = false, known = [], sessionId = '', subscribed = Promise.resolve(() => undefined), readyError, shippedCode = code, scope: given = {} } = {}) {
  const runs = [], reloads = [], selected = [], calls = [], warnings = [], workers = [];
  const state = {
    projects: [{ id: 'P' }], view: 'board', boardPanel: false, generation: 0, sessionId, sessions: known.map(id => ({ id })),
    streams: new Map(), drafts: new Map(), browserAttachments: new Map(), moodboardAttachments: new Map(),
  };
  Object.assign(state.drafts, { flush() {}, reclaimAll() {}, carry() {}, clearText(id) { this.delete(id); } });
  const lists = [Promise.withResolvers(), Promise.withResolvers()];
  let open, dock, queue;
  const started = Promise.withResolvers(), resume = Promise.withResolvers();
  let now = 100;
  const scope = {
    Date: { now: () => now },
    pressInFlight: undefined, pressQueued: undefined, bootPending: undefined, creatingTask: false, taskCreation: undefined,
    pendingMessageForks: new Set(), provisionalCorrections: new Map(), newTaskView: () => true, taskBusyConfiguring: () => false,
    pickHarness: () => ({ id: 'agent' }), providersForChoiceNow: () => [], isChatProject: () => false, launchComposition: () => undefined,
    defaultTeamConfig: null, pendingDrafts: { parkedDraftFiles: new Map(), retryDrafts: new Map(), handoff: () => undefined, retryDraftForProject: () => undefined, paintDraftFirst() {}, openPendingDraft() {
      state.sessions.push({ id: 'draft' });
      runs.push(shipped.selectPendingDraft('draft', true));
      return { id: 'draft' };
    } },
    createFileExplorer: options => options, transcriptVisible: () => true,
    webMode, state, deletedSessions: new Set(), configuringSessions: new Set(), pendingPromptActivity: new Map(),
    CSS: { escape: id => id }, snapDockDuring: work => work(), isPendingDraft: () => false, takeBootThread: () => undefined,
    threadPages: new Map(), withMirrorPrompt: (_, messages) => messages, queueOf: () => [], providersKnown: false, TASK_DESCRIPTION_PREVIEW_LENGTH: 100,
    nextFrame: async () => {}, afterNextPaint: async () => {}, fileIconsReady: Promise.resolve(), preview: false, pendingDeepLink: undefined, overlayReady: false,
    refreshInspector: async () => {},
    openThreadRead: async id => { selected.push(id); return { task: { id }, page: { messages: [] } }; },
    queuedOverlayTask: undefined, openingProjectForTask: undefined,
    run: work => { work.catch(() => undefined); runs.push(work); },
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
    ...given,
  };
  const names = new Proxy(scope, {
    has: (_, key) => typeof key === 'string' && (key in scope || !(key in globalThis)),
    get: (_, key) => key === Symbol.unscopables ? undefined : key in scope ? scope[key] : inert,
  });
  const shipped = new Function('names', `with (names) { ${shippedCode}\nreturn { extra: name => eval(name), request: () => overlayOpenRequest, openBot, openSharedChannel, sharedChannelUi, loading: () => sessionsLoading, saveBoardTaskForm, startBoardTask, fileExplorer, performAgentUiAction, botsOptions, changeTaskProject, createTask, selectPendingDraft, forkAtMessage, editAtMessage, newChat, createChat, reloadSessions, selectSession, openStartupWorkspace, openOverlayTask, removeDeletedSessions, selectProject, addProject }; }`)(names);
  return {
    list: (index, ...ids) => lists[index].resolve(ids.map(id => ({ id }))),
    ...shipped, changed: shipped.reloadSessions, manual: shipped.selectSession, queue,
    start: async () => {
      scope.refreshInspector = () => { started.resolve(); return resume.promise; };
      runs.push(shipped.openStartupWorkspace());
      await started.promise;
      scope.refreshInspector = async () => {};
    },
    replay: resume.resolve,
    state, scope, reloads, selected, calls, warnings, workers, event: open, tick: at => { now = at; }, open: id => open({ sessionId: id }), settled: () => Promise.all(runs),
    drained: async () => { for (let seen = -1; seen !== runs.length;) { seen = runs.length; await Promise.allSettled(runs); } },
    launcher: id => runs.push(shipped.openOverlayTask({ sessionId: id })), overlay: shipped.openOverlayTask, remove: ids => shipped.removeDeletedSessions(ids),
    dock: id => dock.openTask(id),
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
  for (const event of [null, 'A', {}, { sessionId: ' ' }, { sessionId: 'A', at: null }, { sessionId: 'A', at: NaN }]) tray.event(event);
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

test('a project pick cancels a pending launcher listing before project configuration', async () => {
  const tray = mount({ known: ['C'], sessionId: 'C' });
  tray.state.sessions[0].projectId = 'P';
  const correction = Promise.withResolvers();
  tray.scope.provisionalCorrections.set('C', correction.promise);
  tray.launcher('A');
  const changing = tray.changeTaskProject('P');
  tray.list(0, 'A', 'C');
  await tray.settled();
  tray.state.sessions.find(task => task.id === 'C').projectId = 'P';
  tray.scope.provisionalCorrections.clear();
  correction.resolve();
  await changing;
  assert.equal(tray.state.sessionId, 'C');
});

test('a newer dock pick supersedes a Bots click before either listing returns', async () => {
  const tray = mount();
  tray.botsOptions([]).openTask('A');
  tray.dock('B');
  tray.list(0, 'A');
  tray.list(1, 'A', 'B');
  await tray.settled();
  assert.deepEqual(tray.selected, ['B']);
});

for (const automatic of [true, false]) {
  for (const known of [false, true]) {
    test(`a later tray pick wins over ${automatic ? 'restored' : 'explicit'} New task (known: ${known})`, async () => {
      const tray = mount({ known: known ? ['A'] : [] });
      const boot = Promise.withResolvers();
      tray.scope.bootPending = boot.promise;
      if (automatic) await tray.openStartupWorkspace(undefined, 'P');
      else tray.createTask('P');
      const creation = tray.scope.taskCreation;
      tray.open('A');
      boot.resolve();
      await creation;
      tray.list(0, 'A');
      await tray.settled();
      assert.equal(tray.state.sessionId, 'A');
    });
  }
}

test('New task press cancels an older tray listing immediately', async () => {
  const tray = mount();
  const boot = Promise.withResolvers();
  tray.scope.bootPending = boot.promise;
  tray.open('A');
  const creation = tray.createTask('P');
  tray.list(0, 'A');
  await tray.settled();
  boot.resolve();
  await creation;
  assert.deepEqual(tray.selected, ['draft']);
});

test('repeating a New task press after a tray pick makes New task the latest choice again', async () => {
  const tray = mount();
  const boot = Promise.withResolvers();
  tray.scope.bootPending = boot.promise;
  const first = tray.createTask('P');
  tray.open('A');
  const repeated = tray.createTask('P');
  boot.resolve();
  await Promise.all([first, repeated]);
  tray.list(0, 'A', 'draft');
  await tray.settled();
  assert.deepEqual(tray.selected, ['draft']);
});

test('a fork finishing after a dock click stays listed without opening', async () => {
  const tray = mount();
  const fork = Promise.withResolvers(), call = tray.scope.call;
  tray.scope.call = name => name === 'fork_session_at_message' ? fork.promise : call(name);
  const creating = tray.forkAtMessage('C', 1);
  tray.dock('A');
  fork.resolve({ id: 'F' });
  await creating;
  assert.ok(tray.state.sessions.some(s => s.id === 'F'));
  tray.list(0, 'A', 'F');
  await tray.settled();
  assert.deepEqual(tray.selected, ['A']);
});

test('a tray pick during the deep link read wins over the remembered startup thread', async () => {
  const tray = mount({ known: ['A', 'B'] });
  const link = Promise.withResolvers();
  tray.scope.pendingDeepLink = link.promise;
  const starting = tray.openStartupWorkspace('B');
  tray.open('A');
  link.resolve(null);
  await starting;
  await tray.settled();
  assert.deepEqual(tray.selected, ['A']);
});

test('adding a project finishes without clearing a later tray pick', async () => {
  const tray = mount({ known: ['A'] });
  let closed = false;
  const adding = tray.addProject('empty', { isConnected: true });
  tray.open('A');
  tray.scope.closeModal = () => { closed = true; };
  await adding;
  await tray.settled();
  assert.equal(closed, true);
  assert.equal(tray.state.sessionId, 'A');
});

test('a pending agent action check never supersedes a later launcher pick', async () => {
  const tray = mount({ known: ['A', 'C'], sessionId: 'C' });
  const checking = Promise.withResolvers(), call = tray.scope.call;
  tray.scope.call = name => name === 'agent_ui_request_active' ? checking.promise : call(name);
  const opening = tray.performAgentUiAction({ action: 'open_task', sessionId: 'C', args: { taskId: 'A' } });
  tray.launcher('B');
  checking.resolve(true);
  await opening;
  tray.list(0, 'A', 'B', 'C');
  await tray.settled();
  assert.deepEqual(tray.selected, ['B']);
});

test('the file explorer cannot reopen its old context after a project switch and a newer pick', async () => {
  const tray = mount({ known: ['A', 'B'] });
  tray.scope.openFile = (_path, _kind, _staged, context) => tray.manual(context.sessionId);
  const opening = tray.fileExplorer.open('file.txt', { projectId: 'P', sessionId: 'A' });
  tray.open('B');
  await opening;
  await tray.settled();
  assert.deepEqual(tray.selected, ['B']);
});

for (const action of ['forkAtMessage', 'editAtMessage']) {
  test(`a double ${action} opens the fork once`, async () => {
    const tray = mount({ known: ['C'], sessionId: 'C' });
    const fork = Promise.withResolvers(), started = Promise.withResolvers(), calls = [];
    tray.scope.isRunning = () => false;
    tray.scope.contextBlocks = typed => ({ typed });
    tray.scope.call = async name => {
      calls.push(name);
      if (name === 'get_message_content') return 'edit me';
      if (name === 'fork_session_at_message') { started.resolve(); return fork.promise; }
    };
    const first = tray[action]('C', 1);
    await started.promise;
    await tray[action]('C', 1);
    fork.resolve({ id: 'F' });
    await first;
    assert.deepEqual(tray.selected, ['F']);
    assert.equal(calls.filter(name => name === 'fork_session_at_message').length, 1);
    if (action === 'editAtMessage') {
      assert.equal(calls.filter(name => name === 'get_message_content').length, 1);
      assert.equal(tray.state.drafts.get('F'), 'edit me');
    }
  });
}

test('refused project and creation actions leave a pending tray pick alone', async () => {
  const tray = mount({ known: ['C'], sessionId: 'C' });
  tray.open('A');
  tray.scope.taskBusyConfiguring = () => true;
  await assert.rejects(tray.changeTaskProject('P'), /before starting/);
  tray.scope.creatingTask = true;
  await tray.createChat(tray.state.sessions[0]);
  await tray.newChat();
  await tray.createTask('P');
  tray.list(0, 'A', 'C');
  await tray.settled();
  assert.deepEqual(tray.selected, ['A']);
});

test('a live tray pick wins over an earlier dock click that a stalled page handled late', async () => {
  const tray = mount({ known: ['A', 'B'] });
  // A was clicked in the dock, then B in the menu bar at 105. The page handles both only at 110.
  tray.tick(110);
  tray.dock('A');
  tray.open('B');
  tray.list(0, 'A', 'B');
  await tray.settled();
  assert.deepEqual(tray.selected, ['B']);
});

test('a held tray pick loses to a dock click made after it', async () => {
  const tray = mount({ known: ['A', 'B'] });
  tray.tick(110);
  tray.dock('A');
  tray.event({ sessionId: 'B', at: 105 });
  tray.list(0, 'A', 'B');
  await tray.settled();
  assert.deepEqual(tray.selected, ['A']);
});

for (const action of ['New task', 'New chat', 'none', 'before', 'tie', 'rollback']) {
  test(`a held tray pick respects the action time (${action})`, async () => {
    const subscription = Promise.withResolvers(), boot = Promise.withResolvers();
    const tray = mount({ known: ['A', 'chat'], subscribed: subscription.promise });
    tray.scope.bootPending = boot.promise;
    tray.scope.chatTask = task => task.id === 'chat';
    tray.scope.taskStage = () => 'pending';
    const call = tray.scope.call;
    tray.scope.call = async name => {
      if (name === 'tray_listener_ready') tray.event({ sessionId: 'A', at: 100 });
      return call(name);
    };
    tray.tick(action === 'before' ? 90 : action === 'tie' ? 100 : 110);
    const creating = action === 'none' ? undefined : action === 'New chat' ? tray.newChat() : tray.createTask('P');
    if (action === 'rollback') tray.tick(100);
    subscription.resolve(() => {});
    await tray.settled();
    boot.resolve();
    await creating;
    await tray.settled();
    assert.deepEqual(tray.selected, [action === 'New task' ? 'draft' : action === 'New chat' ? 'chat' : 'A']);
  });
}

test('repeating New task renews the generation after a known tray task opened during provider lookup', async () => {
  const tray = mount({ known: ['A'] }), providers = Promise.withResolvers();
  tray.scope.providersForChoiceNow = () => undefined;
  tray.scope.lastLaunchHasDefault = () => false;
  tray.scope.providersForChoice = () => providers.promise;
  const first = tray.createTask('P');
  tray.open('A');
  await tray.settled();
  assert.ok(tray.state.generation > 0);
  const repeated = tray.createTask('P');
  providers.resolve([]);
  await Promise.all([first, repeated]);
  assert.deepEqual(tray.selected, ['A', 'draft']);
});

for (const action of ['save', 'start']) {
  for (const refused of [false, true]) {
    test(`board ${action} reserves navigation through provider validation (refused: ${refused})`, async () => {
      const tray = mount({ known: ['B'] }), providers = Promise.withResolvers(), call = tray.scope.call;
      Object.assign(tray.scope, {
        providersForChoice: () => providers.promise, pickHarness: () => refused ? undefined : { id: 'agent' },
        knownProviders: () => providers.promise, provisionalTasks: new Set(['B']), explicitHarnessSaves: new Map(),
        isRunning: () => false, finishingStreams: new Map(), taskStage: () => 'pending', transientId: -1,
        dialogEl: () => ({ open: true }), loadTeam: async () => false,
        call: name => name === 'create_board_task' ? { id: 'saved' } : call(name),
      });
      tray.launcher('A');
      const pending = action === 'save'
        ? tray.saveBoardTaskForm({ dataset: {}, isConnected: true }, new Map([['title', 'Task']]))
        : tray.startBoardTask('B');
      tray.list(0, 'A', 'B');
      await tray.loading();
      assert.deepEqual(tray.selected, []);
      if (refused && action === 'start') tray.state.sessions.find(task => task.id === 'B').archived = true;
      providers.resolve([]);
      if (refused && action === 'save') await assert.rejects(pending, /installed agents/);
      else await pending;
      await tray.settled();
      assert.deepEqual(tray.selected, [refused ? 'A' : action === 'save' ? 'saved' : 'B']);
    });
  }
}

function readyBoard(tray, providers, call = tray.scope.call) {
  const started = [];
  Object.assign(tray.scope, {
    knownProviders: () => providers.promise, provisionalTasks: new Set(['B', 'C']), explicitHarnessSaves: new Map(),
    isRunning: () => false, finishingStreams: new Map(), taskStage: () => 'pending', transientId: -1, loadTeam: async () => false,
    call: async (name, args) => { if (name === 'start_task') started.push(args.sessionId); return call(name, args); },
  });
  return started;
}

for (const refused of [false, true]) {
  test(`the later of two waiting board Starts decides the open thread (later refused: ${refused})`, async () => {
    const tray = mount({ known: ['B', 'C'] }), providers = Promise.withResolvers();
    const started = readyBoard(tray, providers);
    const first = tray.startBoardTask('B'), second = tray.startBoardTask('C');
    if (refused) tray.state.sessions.find(task => task.id === 'C').archived = true;
    providers.resolve([]);
    await Promise.all([first, second]);
    await tray.settled();
    assert.equal(tray.state.sessionId, refused ? 'B' : 'C');
    assert.deepEqual(started.sort(), refused ? ['B'] : ['B', 'C']);
  });
}

for (const failure of ['no harness', 'create fails']) {
  for (const newer of [false, true]) {
    test(`a launch New task that opens nothing restores the remembered thread (${failure}, newer pick: ${newer})`, async () => {
      const tray = mount({ known: ['A', 'B'] }), boot = Promise.withResolvers(), call = tray.scope.call;
      tray.scope.bootPending = boot.promise;
      if (failure === 'no harness') tray.scope.pickHarness = () => undefined;
      else {
        tray.scope.call = async name => { if (name === 'create_session') throw new Error('create failed'); return call(name); };
        tray.scope.abandonPendingDraft = () => { if (tray.state.sessionId === 'draft') tray.state.sessionId = ''; };
      }
      const creating = tray.createTask('P');
      const outcome = failure === 'no harness' || newer ? creating : assert.rejects(creating, /create failed/);
      await tray.openStartupWorkspace('B');
      assert.deepEqual(tray.selected, [], 'the remembered thread never flashes behind a New task still on its way');
      if (newer) tray.open('A');
      boot.resolve();
      if (newer) assert.equal(await creating, false); else await outcome;
      await tray.settled();
      assert.equal(tray.state.sessionId, newer ? 'A' : 'B');
      if (newer) assert.ok(!tray.selected.includes('B'));
    });
  }
}

for (const action of ['New task', 'New chat', 'Open project']) {
  for (const outcome of ['refused', 'succeeds', 'refused after a newer pick', 'refused before the listing']) {
    test(`${action} that is waiting keeps an earlier pick until it is known to work (${outcome})`, async () => {
      const tray = mount({ known: ['D', 'chat'] }), wait = Promise.withResolvers(), call = tray.scope.call;
      const refused = outcome !== 'succeeds';
      Object.assign(tray.scope, {
        providersForChoiceNow: () => undefined, lastLaunchHasDefault: () => false, providersForChoice: () => wait.promise, chatTask: () => false,
        pickHarness: () => refused ? undefined : { id: 'agent' },
        call: async name => {
          if (name === 'add_project') { await wait.promise; if (refused) throw new Error('not a folder'); }
          return name === 'chat_create' ? { id: 'chat' } : call(name);
        },
      });
      tray.open('A');
      const acting = action === 'New task' ? tray.createTask('P') : action === 'New chat' ? tray.newChat() : tray.addProject('/x', { isConnected: true });
      const done = refused && action === 'Open project' ? assert.rejects(acting, /not a folder/) : acting;
      if (outcome !== 'refused before the listing') { tray.list(0, 'A', 'D', 'chat'); await tray.loading(); await tray.settled(); }
      assert.deepEqual(tray.selected, [], 'the pick waits for the verdict');
      if (outcome === 'refused after a newer pick') tray.open('D');
      wait.resolve([]);
      await done;
      if (outcome === 'refused before the listing') tray.list(0, 'A', 'D', 'chat');
      await tray.settled();
      const opened = { 'New task': ['draft'], 'New chat': ['chat'], 'Open project': [] }[action];
      assert.deepEqual(tray.selected, outcome === 'succeeds' ? opened : outcome === 'refused after a newer pick' ? ['D'] : ['A']);
    });
  }
}

test('a tray pick held from before a refused New task opens, and refusals made out of order still find it', async () => {
  const tray = mount({ known: ['A'] }), providers = Promise.withResolvers(), folder = Promise.withResolvers(), call = tray.scope.call;
  Object.assign(tray.scope, {
    providersForChoiceNow: () => undefined, lastLaunchHasDefault: () => false, providersForChoice: () => providers.promise, pickHarness: () => undefined,
    call: name => name === 'add_project' ? folder.promise : call(name),
  });
  tray.tick(110);
  const creating = tray.createTask('P');
  tray.tick(120);
  const adding = assert.rejects(tray.addProject('/x', { isConnected: true }), /cancelled/);
  tray.event({ sessionId: 'A', at: 105 });
  folder.reject(new Error('cancelled'));
  await adding;
  assert.deepEqual(tray.selected, [], 'New task still has its turn');
  providers.resolve([]);
  await creating;
  await tray.settled();
  assert.deepEqual(tray.selected, ['A']);
});

test('a launcher pick queued during startup survives a refused Open project', async () => {
  const tray = mount({ known: ['A', 'B'] }), call = tray.scope.call;
  tray.scope.call = async name => { if (name === 'add_project') throw new Error('not a folder'); return call(name); };
  tray.queue({ sessionId: 'A' });
  await assert.rejects(tray.addProject('/x', { isConnected: true }), /not a folder/);
  tray.list(0, 'A', 'B');
  await tray.openStartupWorkspace('B');
  await tray.settled();
  assert.deepEqual(tray.selected, ['A']);
});

test('an action captured during a refused New task can still open its result', async () => {
  const tray = mount({ known: ['C'], sessionId: 'C' }), providers = Promise.withResolvers(), fork = Promise.withResolvers(), call = tray.scope.call;
  Object.assign(tray.scope, {
    providersForChoiceNow: () => undefined, lastLaunchHasDefault: () => false, providersForChoice: () => providers.promise, pickHarness: () => undefined,
    call: name => name === 'fork_session_at_message' ? fork.promise : call(name),
  });
  const creating = tray.createTask('P');
  const forking = tray.forkAtMessage('C', 1);
  providers.resolve([]);
  await creating;
  fork.resolve({ id: 'F' });
  await forking;
  assert.deepEqual(tray.selected, ['F']);
});

test('New task and New chat stop showing busy when the queued press is turned away', async () => {
  const tray = mount(), boot = Promise.withResolvers();
  const buttons = Object.fromEntries(['new-task', 'new-chat'].map(action => {
    const attributes = new Map();
    return [action, { style: { removeProperty() {} }, setAttribute: (name, value) => attributes.set(name, value), hasAttribute: name => attributes.has(name), removeAttribute: name => attributes.delete(name) }];
  }));
  tray.scope.document = { querySelectorAll: selector => [buttons[/data-action="([^"]+)"/.exec(selector)[1]]] };
  tray.scope.bootPending = boot.promise;
  const first = tray.createTask('P'), queued = tray.newChat();
  assert.ok(buttons['new-task'].hasAttribute('aria-busy') && buttons['new-chat'].hasAttribute('aria-busy'));
  tray.scope.creatingTask = true; // A New task moved to No project holds creation meanwhile.
  boot.resolve();
  assert.deepEqual(await Promise.all([first, queued]), [false, false]);
  assert.equal(buttons['new-task'].hasAttribute('aria-busy'), false);
  assert.equal(buttons['new-chat'].hasAttribute('aria-busy'), false);
});

// Every action that claims a turn opens, holds its place, or gives the turn back.
function slowAgents(tray) {
  const providers = Promise.withResolvers();
  Object.assign(tray.scope, { providersForChoiceNow: () => undefined, lastLaunchHasDefault: () => false, providersForChoice: () => providers.promise, chatTask: () => false });
  return () => providers.resolve([]);
}
function onCall(tray, answers) {
  const call = tray.scope.call;
  tray.scope.call = (name, args) => name in answers ? answers[name](args) : call(name, args);
}
const refusing = message => async () => { throw new Error(message); };

for (const listed of ['before', 'after']) {
  for (const action of ['fork', 'edit', 'change project', 'open bot']) {
    test(`a failed ${action} gives a waiting pick its turn back (listed ${listed} the failure)`, async () => {
      const tray = mount({ known: ['C'], sessionId: 'C' }), reply = Promise.withResolvers();
      tray.state.sessions[0].projectId = 'P';
      Object.assign(tray.scope, { contextBlocks: typed => ({ typed }), isRunning: () => false, sidebarBots: [] });
      onCall(tray, { fork_session_at_message: () => reply.promise, get_message_content: () => reply.promise, configure_session: () => reply.promise, bot_desktop_thread: () => reply.promise });
      tray.open('A');
      const acting = action === 'fork' ? tray.forkAtMessage('C', 1) : action === 'edit' ? tray.editAtMessage('C', 1)
        : action === 'open bot' ? tray.openBot('bot') : tray.changeTaskProject('Q');
      const failed = assert.rejects(acting, /broken/);
      if (listed === 'before') { tray.list(0, 'A', 'C'); await tray.drained(); }
      assert.deepEqual(tray.selected, []);
      reply.reject(new Error('broken'));
      await failed;
      if (listed === 'after') { tray.state.sessions = [...tray.state.sessions]; tray.list(0, 'A', 'C'); }
      await tray.drained();
      assert.deepEqual(tray.selected, ['A']);
    });
  }
}

for (const target of ['missing', 'deleted', 'unlisted']) {
  for (const agents of ['before', 'after']) {
    test(`New task opens when a later pick turns out ${target} (agents known ${agents} that)`, async () => {
      const tray = mount({ known: target === 'deleted' ? ['X'] : [] }), agentsKnown = slowAgents(tray);
      if (target === 'deleted') tray.scope.deletedSessions.add('X');
      const creating = tray.createTask('P');
      if (target === 'deleted') tray.dock('X'); else tray.open('X');
      if (agents === 'before') { agentsKnown(); await creating; }
      assert.deepEqual(tray.selected, []);
      if (target === 'unlisted') tray.reloads[0].reject(new Error('offline')); else tray.list(0);
      await tray.drained();
      if (agents === 'after') { agentsKnown(); await creating; }
      await tray.drained();
      assert.deepEqual(tray.selected, ['draft']);
    });
  }
}

for (const overtaken of [false, true]) {
  test(`one Enter in a New task sends once its session exists (${overtaken ? 'back after a missing menu bar pick' : 'undisturbed'})`, async () => {
    const tray = draftMount({ shippedCode: enterCode }), agentsKnown = slowAgents(tray), created = Promise.withResolvers(), sent = [];
    const field = { value: '', dataset: { get sessionId() { return tray.state.sessionId; } } };
    Object.assign(tray.scope, {
      promptField: () => field, dispatchDraft: async () => { sent.push([tray.state.sessionId, field.value]); },
      finishPendingDraftOpen() {}, threadLoading: () => false,
    });
    tray.scope.attachments.capturePending = () => undefined;
    Object.assign(tray.scope.pendingDrafts, { pendingDraftPaintActive: () => false, flushPendingDraftPaint: () => false });
    onCall(tray, { create_session: () => created.promise });
    const creating = tray.createTask('P');
    if (overtaken) tray.open('X');
    agentsKnown();
    if (overtaken) { await creating; tray.list(0); }
    for (let turn = 0; tray.state.sessionId !== 'draft' && turn < 100; turn++) await Promise.resolve();
    assert.equal(tray.state.sessionId, 'draft', 'the New task is on screen');
    field.value = 'ship it';
    const sending = tray.extra('sendDraft')();
    for (let turn = 0; turn < 100; turn++) await Promise.resolve();
    assert.deepEqual(sent, [], 'nothing goes out before the session exists');
    created.resolve({ id: 'D', draft: true, projectId: 'P' });
    await Promise.all([creating, sending]);
    await tray.drained();
    assert.deepEqual(sent, [['D', 'ship it']]);
    assert.equal(tray.scope.taskCreation, undefined, 'nothing is left waiting');
  });
}

for (const later of ['deleted', 'unlisted']) {
  test(`a waiting pick opens when the dock pick after it is ${later}`, async () => {
    const tray = mount();
    if (later === 'deleted') tray.scope.deletedSessions.add('B');
    tray.open('A');
    tray.dock('B');
    tray.list(0, 'A');
    if (later === 'deleted') tray.list(1, 'A');
    else { while (tray.reloads.length < 2) await Promise.resolve(); tray.reloads[1].reject(new Error('offline')); }
    await tray.drained();
    assert.deepEqual(tray.selected, ['A']);
  });
}

for (const [first, opened] of [['New task', 'draft'], ['New chat', 'chat']]) {
  test(`${first} that is ready before a later Open project fails still opens`, async () => {
    const tray = mount({ known: ['chat'] }), agentsKnown = slowAgents(tray), folder = Promise.withResolvers();
    onCall(tray, { add_project: () => folder.promise, chat_create: async () => ({ id: 'chat' }), list_projects: async () => [{ id: 'P' }] });
    const creating = first === 'New task' ? tray.createTask('P') : tray.newChat();
    const adding = assert.rejects(tray.addProject('/x', { isConnected: true }), /not a folder/);
    agentsKnown();
    await creating;
    assert.deepEqual(tray.selected, []);
    folder.reject(new Error('not a folder'));
    await adding;
    await tray.drained();
    assert.deepEqual(tray.selected, [opened]);
  });

  test(`${first} opens when the creation queued behind it fails`, async () => {
    const tray = mount({ known: ['chat'] }), agentsKnown = slowAgents(tray), created = [];
    onCall(tray, {
      chat_create: async () => { created.push('chat'); if (first === 'New task') throw new Error('no folder'); return { id: 'chat' }; },
      create_session: async () => { created.push('task'); if (first === 'New chat') throw new Error('no task'); return []; },
      list_projects: async () => [{ id: 'P' }],
    });
    tray.scope.abandonPendingDraft = () => { tray.state.sessions = tray.state.sessions.filter(task => task.id !== 'draft'); tray.state.sessionId = ''; };
    const creating = first === 'New task' ? tray.createTask('P') : tray.newChat();
    const failed = assert.rejects(first === 'New task' ? tray.newChat() : tray.createTask('P'), /no (folder|task)/);
    agentsKnown();
    await creating;
    await failed;
    await tray.drained();
    assert.equal(tray.state.sessionId, opened);
    assert.deepEqual(created, first === 'New task' ? ['chat', 'task'] : ['task', 'chat']);
  });
}

function draftMount(options) {
  const tray = mount({ shippedCode: draftCode, ...options });
  tray.state.messages = []; tray.state.attachments = [];
  Object.assign(tray.scope, {
    isPendingDraft: id => id === 'draft', unreadableFields: () => [], isRunning: () => false,
    attachments: { list: () => [], hasPending: () => false, clear() {}, retarget() {}, restore() {} },
    voiceDictation: { ownsThread: () => false, detach() {}, migrateThread() {} }, btwPanel: { hasUnlinkedDraft: () => false, forgetUnlinkedDraft() {}, moveUnlinkedDraft() {} },
    btwDrafts: new Map(), draftWaitingSends: new Map(), explicitHarnessSaves: new Map(), provisionalTasks: new Set(), promptField: () => null,
  });
  tray.scope.pendingDrafts.canPaintDraftFirst = () => false;
  tray.scope.pendingDrafts.openPendingDraft = () => {
    const previousId = tray.state.sessionId;
    tray.state.sessions = [{ id: 'draft', draft: true, projectId: 'P' }, ...tray.state.sessions];
    tray.scope.run(tray.selectPendingDraft('draft', true));
    return { id: 'draft', previousId, generation: tray.state.generation };
  };
  return tray;
}

for (const typed of ['', 'half a thought']) {
  test(`New task pressed again after a thread click opens the draft already being created (typed: ${Boolean(typed)})`, async () => {
    const tray = draftMount({ known: ['C'], sessionId: 'C' }), created = Promise.withResolvers();
    let creations = 0;
    onCall(tray, { create_session: () => { creations++; return created.promise; } });
    const first = tray.createTask('P');
    assert.equal(tray.state.sessionId, 'draft');
    if (typed) tray.state.drafts.set('draft', typed);
    await tray.manual('C');
    const second = tray.createTask('P');
    created.resolve({ id: 'D', draft: true, projectId: 'P' });
    assert.deepEqual(await Promise.all([first, second]), [true, true]);
    await tray.drained();
    assert.equal(tray.state.sessionId, 'D');
    assert.equal(tray.state.drafts.get('D') ?? '', typed);
    assert.equal(creations, 1);
    assert.deepEqual(tray.state.sessions.map(task => task.id).sort(), ['C', 'D']);
  });
}

test('New task pressed again after a thread click reopens the kept draft that is still loading', async () => {
  const tray = draftMount({ known: ['C', 'K'], sessionId: 'C' }), loading = Promise.withResolvers(), read = tray.scope.openThreadRead;
  Object.assign(tray.state.sessions[1], { draft: true, projectId: 'P' });
  tray.state.drafts.set('K', 'kept');
  tray.scope.openThreadRead = async id => { const page = await read(id); if (id === 'K') await loading.promise; return page; };
  onCall(tray, { create_session: refusing('a second draft was created') });
  const first = tray.createTask('P');
  await Promise.resolve();
  assert.equal(tray.state.sessionId, 'K');
  await tray.manual('C');
  const second = tray.createTask('P');
  loading.resolve();
  assert.deepEqual(await Promise.all([first, second]), [true, true]);
  await tray.drained();
  assert.equal(tray.state.sessionId, 'K');
});

test('a fork that finished while a later pick was undecided opens when that pick is missing', async () => {
  const tray = mount({ known: ['C'], sessionId: 'C' });
  onCall(tray, { fork_session_at_message: async () => ({ id: 'F' }) });
  const forking = tray.forkAtMessage('C', 1);
  tray.open('X');
  await forking;
  assert.deepEqual(tray.selected, []);
  tray.list(0, 'C', 'F');
  await tray.drained();
  assert.deepEqual(tray.selected, ['F']);
});

test('a New task that held its place stays closed once a later pick opened, whatever is refused afterwards', async () => {
  const tray = mount({ known: ['B'] }), agentsKnown = slowAgents(tray);
  onCall(tray, { add_project: refusing('not a folder') });
  const creating = tray.createTask('P');
  tray.open('X');
  agentsKnown();
  await creating;
  tray.open('B');
  tray.list(0, 'B');
  await tray.drained();
  await assert.rejects(tray.addProject('/x', { isConnected: true }), /not a folder/);
  await tray.drained();
  assert.deepEqual(tray.selected, ['B']);
});

test('opening a shared channel is the latest choice, and a thread picked after it leaves the channel', async () => {
  const tray = mount({ known: ['B'] });
  tray.scope.loadSharedChannels = async () => ({ openSharedChannel: async (id, ui) => ui.openChannel(id) });
  tray.open('A');
  await tray.openSharedChannel('launch');
  tray.list(0, 'A', 'B');
  await tray.drained();
  assert.equal(tray.state.sharedChannelId, 'launch');
  assert.deepEqual(tray.selected, []);
  tray.open('B');
  await tray.drained();
  assert.equal(tray.state.sharedChannelId, '');
  assert.deepEqual(tray.selected, ['B']);
});

for (const failed of [false, true]) {
  test(`a new channel keeps the place of its submission (creation failed: ${failed})`, async () => {
    const tray = mount(), ui = tray.sharedChannelUi(), reply = Promise.withResolvers();
    onCall(tray, { bot_shared_channel_create: () => reply.promise });
    tray.open('A');
    const creating = ui.call('bot_shared_channel_create').then(channel => ui.openChannel(channel.id), error => ui.notifyError(error.message));
    tray.open('X');
    if (failed) reply.reject(new Error('taken')); else reply.resolve({ id: 'launch' });
    await creating;
    tray.list(0, 'A');
    while (tray.reloads.length < 2) await Promise.resolve();
    tray.list(1, 'A');
    await tray.drained();
    assert.equal(tray.state.sharedChannelId ?? '', failed ? '' : 'launch');
    assert.deepEqual(tray.selected, failed ? ['A'] : []);
  });
}

const sendCode = shippedSource(['planningTasks', 'carryCommand', 'sendCloud', 'sendRemote', 'performSlashAction', 'callForDialogOpen']);
function sendMount() {
  const tray = mount({ known: ['C', 'S'], sessionId: 'C', shippedCode: sendCode });
  tray.state.attachments = []; tray.state.messages = [];
  Object.assign(tray.scope, {
    harnessRefusal: () => undefined, provider: () => undefined, stream: () => ({ tools: [] }), isRunning: () => false, behindText: () => undefined,
    attachments: { imageIds: () => [], contextFor: () => '', consume() {} }, github: { contextFor: async () => '' }, tokenSaver: { contextFor: async () => '' },
    voiceDictation: { beginSubmit: () => () => {} }, remoteChecks: new Set(), remoteStartCancels: new Set(), runEndings: new Map(), transientId: -1,
    trackRemoteStart: (_id, _target, start) => start('start'), browserContextText: () => '', MAX_IMAGES: 4, project: () => undefined,
    projectTitle: () => 'P', console: { warn() {}, error() {} },
  });
  return tray;
}
const sends = {
  sendCloud: (tray, opening) => tray.extra('sendCloud')(tray.state.sessions[0], { provider: 'x' }, 'hi', 'hi', [], opening),
  sendRemote: (tray, opening) => tray.extra('sendRemote')(tray.state.sessions[0], { name: 'Mac', deviceId: 'd' }, 'hi', 'hi', [], opening),
  '/fork': (tray, opening) => tray.extra('performSlashAction')('fork', '', tray.state.sessions[0], opening),
};
for (const [name, send] of Object.entries(sends)) {
  test(`${name} that fails gives a waiting pick its turn back`, async () => {
    const tray = sendMount();
    onCall(tray, { cloud_agent_start: refusing('offline'), remote_start_task: refusing('offline'), fork_codex_task: refusing('offline'), remote_repo_check: async () => ({ repo: 'r' }) });
    tray.open('A');
    // A failed start on another computer reports itself in the composer and returns quietly.
    await send(tray, tray.request()).catch(error => assert.match(error.message, /offline/));
    tray.list(0, 'A', 'C', 'S');
    await tray.drained();
    assert.deepEqual(tray.selected, ['A']);
  });

  for (const later of ['missing', 'known']) {
    test(`${name} validated after a later ${later} pick was made keeps the place it was sent in`, async () => {
      const tray = sendMount(), opening = tray.request();
      onCall(tray, { cloud_agent_start: async () => ({ id: 'S' }), remote_start_task: async () => ({ sessionId: 'S' }), fork_codex_task: async () => ({ id: 'S' }), remote_repo_check: async () => ({ repo: 'r' }) });
      const known = later === 'known' ? ['X'] : [];
      tray.state.sessions.push(...known.map(id => ({ id })));
      tray.open('X');
      const sending = send(tray, opening);
      assert.deepEqual(tray.selected, known);
      tray.list(0, 'C', 'S', ...known);
      tray.list(1, 'C', 'S', ...known);
      await sending;
      await tray.drained();
      assert.deepEqual(tray.selected, [later === 'known' ? 'X' : 'S']);
    });
  }
}

for (const dialog of ['open', 'closed']) {
  test(`a worktree or import that fails or lands in a closed dialog gives its turn back (dialog: ${dialog})`, async () => {
    const tray = sendMount(), content = { isConnected: true };
    tray.scope.dialogEl = () => ({ open: dialog === 'open', firstElementChild: content });
    onCall(tray, { create_worktree: dialog === 'open' ? refusing('exists') : async () => ({ id: 'W' }) });
    tray.open('A');
    await tray.extra('callForDialogOpen')('create_worktree').catch(error => assert.match(error.message, /exists/));
    tray.list(0, 'A', 'C', 'S');
    await tray.drained();
    assert.deepEqual(tray.selected, ['A']);
  });
}

test('an opened project that a later missing pick overtook still opens', async () => {
  const tray = mount({ known: ['C'], sessionId: 'C' });
  let closed = 0;
  tray.scope.closeModal = () => { closed++; };
  const adding = tray.addProject('/x', { isConnected: true });
  tray.open('X');
  await adding;
  assert.equal(tray.state.sessionId, 'C');
  tray.list(0, 'C');
  await tray.drained();
  assert.equal(tray.state.sessionId, '', 'the empty project is open');
  assert.equal(closed, 1, 'only its own dialog closes');
});

test('a queued press replaced by another that fails opens after all, once', async () => {
  const tray = mount({ known: ['chat'] }), agentsKnown = slowAgents(tray), failures = [];
  let harnesses = 0;
  Object.assign(tray.scope, { pickHarness: () => ({ id: 'agent' }), abandonPendingDraft: () => { tray.state.sessionId = ''; } });
  onCall(tray, { chat_create: async () => { harnesses++; return { id: 'chat' }; }, create_session: refusing('no task'), list_projects: async () => [{ id: 'P' }] });
  const first = tray.createTask('P'), chat = tray.newChat(), last = tray.createTask('Q').catch(error => failures.push(error.message));
  agentsKnown();
  assert.deepEqual(await Promise.all([first, chat]), [false, false]);
  await last;
  await tray.drained();
  assert.deepEqual(failures, ['no task']);
  assert.equal(tray.state.sessionId, 'chat');
  assert.equal(harnesses, 1);
});

test('New task pressed again after its untouched draft was left and discarded opens a fresh one', async () => {
  const tray = draftMount({ known: ['C'], sessionId: 'C' }), loading = Promise.withResolvers(), read = tray.scope.openThreadRead;
  let creations = 0;
  tray.scope.openThreadRead = async id => { const page = await read(id); if (id === 'D1') await loading.promise; return page; };
  tray.scope.afterNextPaint = async () => {};
  onCall(tray, { create_session: async () => ({ id: `D${++creations}`, draft: true, projectId: 'P' }) });
  const first = tray.createTask('P');
  while (tray.state.sessionId !== 'D1') await Promise.resolve();
  const leaving = tray.manual('C');
  const second = tray.createTask('P');
  loading.resolve();
  await Promise.all([first, leaving]);
  assert.equal(await second, true);
  await tray.drained();
  assert.equal(tray.state.sessionId, creations === 1 ? 'D1' : 'D2');
  assert.ok(tray.state.sessions.some(task => task.id === tray.state.sessionId));
});

const launchCode = shippedSource(['planningTasks', 'carryCommand', 'launchPandaOsAgent', 'openPandaOsAgent', 'sendPandaOsPrompt', 'shownPrompt', 'instruction', 'startHubTask', 'showDeploy', 'openedDraft', 'performSlashAction', 'composerItems', 'sendIntent', 'intentHolds'])
  .replace("import('./deploy')", 'loadDeploy()');
const planCode = shippedSource(['planningTasks', 'carryCommand', 'leaveDraft', 'discardDraft', 'draftKept', 'shownPrompt', 'instruction', 'performSlashAction'])
  .replace("import('./deploy')", 'loadDeploy()');
/** Records what is sent and where: `composer` through the open thread's prompt, `background` to a thread that is not open. */
function launchMount() {
  const tray = mount({ known: ['C', 'B'], sessionId: 'C', shippedCode: launchCode }), sent = [], prompts = new Map();
  tray.state.messages = []; tray.state.attachments = []; tray.state.queueHolds = new Map();
  const promptField = () => {
    const id = tray.state.sessionId;
    if (!prompts.has(id)) prompts.set(id, { dataset: { sessionId: id }, value: '', focused: 0, focus() { this.focused++; }, setSelectionRange() {}, dispatchEvent() {} });
    return prompts.get(id);
  };
  let settingsClosed = 0;
  Object.assign(tray.scope, {
    promptField, document: new Proxy({ querySelector: selector => selector === '#prompt' ? promptField() : inert }, { get: (known, key) => known[key] ?? inert }), isRunning: () => false, finishingStreams: new Map(), rememberedModel: () => 'default',
    upsertSession: task => { if (!tray.state.sessions.some(item => item.id === task.id)) tray.state.sessions.push(task); },
    send: async () => { sent.push(`composer ${tray.state.sessionId}: ${promptField().value}`); tray.state.drafts.delete(tray.state.sessionId); },
    deliverQueued: async (task, entry) => { sent.push(`background ${task.id}: ${entry.text}`); },
    restoreComposerDraft: (task, text) => { tray.state.drafts.set(task.id, text); }, closeSettings: () => { settingsClosed++; },
    voiceDictation: { prepareSubmit: () => true, ownsThread: () => false, detach() {} },
  });
  const chat = Promise.withResolvers();
  onCall(tray, { chat_create: () => chat.promise, list_projects: async () => [{ id: 'P' }] });
  const launch = (autoSend = true) => tray.extra('launchPandaOsAgent')({ provider: 'agent', prompt: 'set up', title: '', mode: 'ask', autoSend });
  return { tray, sent, prompt: promptField, chat, launch, settingsClosed: () => settingsClosed };
}

test('a PandaOS launch that is still the latest selects its chat, then sends', async () => {
  const { tray, sent, prompt, chat, launch, settingsClosed } = launchMount();
  const launching = launch();
  chat.resolve({ id: 'S' });
  await launching;
  assert.deepEqual(tray.selected, ['S']);
  assert.deepEqual(sent, ['composer S: set up']);
  assert.equal(settingsClosed(), 1);
  assert.equal(prompt().focused, 1);
});

test('an overtaken PandaOS launch sends once, and a later refusal opens its chat without sending again', async () => {
  const { tray, sent, chat, launch, settingsClosed } = launchMount();
  const launching = launch();
  tray.open('X');
  chat.resolve({ id: 'S' });
  await launching;
  assert.equal(tray.state.sessionId, 'C');
  assert.deepEqual(sent, ['background S: set up']);
  assert.equal(settingsClosed(), 0);
  tray.list(0, 'C', 'B', 'S');
  await tray.drained();
  assert.equal(tray.state.sessionId, 'S');
  assert.deepEqual(sent, ['background S: set up']);
});

test('an overtaken PandaOS launch sends once behind a thread that opened, and leaves it alone', async () => {
  const { tray, sent, prompt, chat, launch, settingsClosed } = launchMount();
  const launching = launch();
  tray.open('B');
  chat.resolve({ id: 'S' });
  await launching;
  await tray.drained();
  assert.equal(tray.state.sessionId, 'B');
  assert.deepEqual(sent, ['background S: set up']);
  assert.deepEqual([settingsClosed(), prompt().focused, prompt().value], [0, 0, '']);
});

test('a PandaOS launch refused before its background send ends still sends once', async () => {
  const { tray, sent, chat, launch } = launchMount(), delivery = Promise.withResolvers(), deliver = tray.scope.deliverQueued;
  tray.scope.deliverQueued = async (...args) => { await deliver(...args); await delivery.promise; };
  const launching = launch();
  tray.open('X');
  chat.resolve({ id: 'S' });
  for (let turn = 0; !sent.length && turn < 100; turn++) await Promise.resolve();
  assert.equal(sent.length, 1);
  tray.list(0, 'C', 'B', 'S');
  await tray.drained();
  assert.equal(tray.state.sessionId, 'S');
  delivery.resolve();
  await launching;
  assert.deepEqual(sent, ['background S: set up']);
});

for (const overtaken of [false, true]) {
  test(`a PandaOS launch whose send fails reports it and leaves Settings open (overtaken: ${overtaken})`, async () => {
    const { tray, chat, launch, settingsClosed } = launchMount();
    Object.assign(tray.scope, { send: refusing('offline'), deliverQueued: refusing('offline') });
    const failed = assert.rejects(launch(), /offline/);
    if (overtaken) tray.open('B');
    chat.resolve({ id: 'S' });
    await failed;
    assert.equal(tray.state.drafts.get('S'), 'set up', 'the prompt is kept in its chat');
    assert.equal(settingsClosed(), 0);
  });
}

test('a PandaOS launch left while its send still waited goes out in the background, once', async () => {
  const { tray, sent, chat, launch } = launchMount();
  // As with Council turning on: send() gives up without a word once another thread is open.
  tray.scope.send = async () => { await tray.manual('B'); };
  const launching = launch();
  chat.resolve({ id: 'S' });
  await launching;
  assert.deepEqual(sent, ['background S: set up']);
  assert.equal(tray.state.drafts.has('S'), false);
  assert.equal(tray.state.sessionId, 'B');
});

test('an overtaken PandaOS review keeps its prompt as a draft and sends nothing', async () => {
  const { tray, sent, prompt, chat, launch } = launchMount();
  const launching = launch(false);
  tray.open('X');
  chat.resolve({ id: 'S' });
  await launching;
  assert.equal(tray.state.drafts.get('S'), 'set up');
  tray.list(0, 'C', 'B', 'S');
  await tray.drained();
  assert.equal(tray.state.sessionId, 'S');
  assert.equal(prompt().value, 'set up');
  assert.deepEqual(sent, []);
});

test('/fork with a message keeps it as the fork\'s draft when another thread was opened meanwhile', async () => {
  const { tray, sent } = launchMount(), fork = Promise.withResolvers();
  onCall(tray, { fork_codex_task: () => fork.promise });
  const forking = tray.extra('performSlashAction')('fork', 'try again', tray.state.sessions[0], tray.request());
  tray.open('B');
  fork.resolve({ id: 'S' });
  await forking;
  assert.equal(tray.state.sessionId, 'B');
  assert.deepEqual(sent, []);
  assert.equal(tray.state.drafts.get('S'), 'try again');
});

/** Opens a shared channel over the open thread, which stays selected; the thread's prompt field is gone meanwhile. */
async function coverWithChannel(tray) {
  const open = tray.scope.promptField;
  tray.scope.promptField = () => tray.state.sharedChannelId ? null : open();
  tray.scope.loadSharedChannels = async () => ({ openSharedChannel: async (id, ui) => ui.openChannel(id) });
  await tray.openSharedChannel('launch');
  assert.deepEqual([tray.state.sharedChannelId, tray.state.sessionId === ''], ['launch', false]);
}

for (const covered of ['a shared channel', 'a missing prompt field']) {
  test(`/plan with a message and an image keeps both in its thread behind ${covered}, sending nothing`, async () => {
    const { tray, sent } = launchMount(), preference = Promise.withResolvers(), drafted = [], images = new Map([['C', ['shot.png']]]);
    tray.scope.attachments = { list: id => images.get(id) ?? [], consume: id => images.delete(id) };
    tray.scope.restoreComposerDraft = (task, text) => { drafted.push([task.id, text]); };
    tray.state.drafts.set('B', 'other text');
    onCall(tray, { set_task_preference: () => preference.promise });
    const planning = tray.extra('performSlashAction')('plan', 'map it out', tray.state.sessions[0], tray.request());
    if (covered === 'a shared channel') await coverWithChannel(tray); else tray.scope.promptField = () => null;
    preference.resolve({});
    await planning;
    assert.equal(tray.state.sessionId, 'C');
    assert.deepEqual([sent, drafted], [[], [['C', 'map it out']]]);
    assert.deepEqual(images.get('C'), ['shot.png']);
    assert.equal(tray.state.drafts.get('B'), 'other text');
  });

  test(`a PandaOS prompt goes out once, in the background, behind ${covered}`, async () => {
    const { tray, sent } = launchMount();
    if (covered === 'a shared channel') await coverWithChannel(tray); else tray.scope.promptField = () => null;
    await tray.extra('sendPandaOsPrompt')(tray.state.sessions[0], 'set up');
    assert.deepEqual(sent, ['background C: set up']);
    assert.equal(tray.state.drafts.has('C'), false);
  });
}

test('/plan behind a shared channel that kept the old prompt field still leaves its text as the draft', async () => {
  const { tray, sent, prompt } = launchMount(), field = prompt();
  await coverWithChannel(tray);
  tray.scope.promptField = () => field;
  onCall(tray, { set_task_preference: async () => ({}) });
  await tray.extra('performSlashAction')('plan', 'map it out', tray.state.sessions[0], tray.request());
  assert.deepEqual(sent, []);
  assert.equal(tray.state.drafts.get('C'), 'map it out');
});

test('a PandaOS launch covered by a shared channel while its send still waited goes out in the background, once', async () => {
  const { tray, sent, chat, launch } = launchMount();
  tray.scope.send = () => coverWithChannel(tray);
  const launching = launch();
  chat.resolve({ id: 'S' });
  await launching;
  assert.equal(tray.state.sessionId, 'S');
  assert.deepEqual(sent, ['background S: set up']);
  assert.equal(tray.state.drafts.has('S'), false);
});

test('a PandaOS prompt already sent when a shared channel opens is not sent again', async () => {
  const { tray, sent } = launchMount(), send = tray.scope.send;
  tray.scope.send = async () => { await send(); await coverWithChannel(tray); };
  await tray.extra('sendPandaOsPrompt')(tray.state.sessions[0], 'set up');
  assert.deepEqual(sent, ['composer C: set up']);
});

/** Types `/plan map it out` in `id`, opens B while the preference is still saving, then lets it finish (`before` runs first). */
async function planThenLeave({ tray, sent }, id, before = () => {}, answer = { resolve: {} }) {
  const preference = Promise.withResolvers(), drafted = [], task = tray.state.sessions.find(item => item.id === id);
  tray.scope.restoreComposerDraft = (target, text) => { drafted.push([target.id, text]); tray.state.drafts.set(target.id, text); };
  tray.scope.deliverQueued = async (target, entry) => { sent.push(`background ${target.id}: ${entry.text}`); };
  onCall(tray, { set_task_preference: () => preference.promise });
  const planning = tray.extra('performSlashAction')('plan', 'map it out', task, tray.request());
  await tray.manual('B');
  before(task);
  if (answer.reject) preference.reject(answer.reject); else preference.resolve(answer.resolve);
  await planning;
  assert.equal(tray.state.sessionId, 'B');
  return drafted;
}

const leftThreads = {
  idle: () => {}, running: task => { task.status = 'running'; }, archived: task => { task.archived = true; },
};
for (const [name, change] of Object.entries(leftThreads)) {
  test(`/plan with a message for a thread left meanwhile (${name}) keeps it as that thread's draft, sending nothing`, async () => {
    const mounted = launchMount(), { tray, sent } = mounted;
    tray.scope.isRunning = id => tray.state.sessions.find(item => item.id === id)?.status === 'running';
    const drafted = await planThenLeave(mounted, 'C', change);
    assert.deepEqual(sent, []);
    assert.deepEqual(drafted, [['C', 'map it out']]);
  });
}

test('/plan with a message and an image for a thread left meanwhile keeps both there, sending nothing', async () => {
  const mounted = launchMount(), { tray, sent } = mounted, images = new Map([['C', ['shot.png']]]);
  tray.scope.attachments = { list: id => images.get(id) ?? [], consume: id => images.delete(id) };
  const drafted = await planThenLeave(mounted, 'C');
  assert.deepEqual(sent, []);
  assert.deepEqual(drafted, [['C', 'map it out']]);
  assert.deepEqual(images.get('C'), ['shot.png']);
});

for (const [action, text] of [['init', '/init'], ['recap', '/recap'], ['plan', 'map it out']]) {
  test(`/${action} left while its send still waited stays as that thread's draft, once`, async () => {
    const { tray, sent } = launchMount(), drafted = [];
    Object.assign(tray.scope, {
      slashInstruction: name => `/${name}`, send: async () => { await tray.manual('B'); },
      restoreComposerDraft: (...args) => { drafted.push(args); },
    });
    onCall(tray, { set_task_preference: async () => ({}) });
    await tray.extra('performSlashAction')(action, action === 'plan' ? text : '', tray.state.sessions[0], tray.request());
    assert.equal(tray.state.sessionId, 'B');
    assert.deepEqual([sent, drafted], [[], []]);
    assert.equal(tray.state.drafts.get('C'), text);
  });
}

/** Runs a slash command in C and lets `meanwhile` act while its preference saves; `/init` and `/recap` save none. */
async function planMeanwhile(meanwhile) {
  const mounted = launchMount(), { tray } = mounted, preference = Promise.withResolvers(), drafted = [];
  tray.scope.restoreComposerDraft = (task, text) => { drafted.push([task.id, text]); };
  onCall(tray, { set_task_preference: () => preference.promise });
  const planning = tray.extra('performSlashAction')('plan', 'map it out', tray.state.sessions[0], tray.request());
  await meanwhile(mounted);
  preference.resolve({});
  await planning;
  assert.equal(tray.state.sessionId, 'C');
  return { ...mounted, drafted };
}
const leaveAndReturn = async ({ tray }) => { await tray.manual('B'); await tray.manual('C'); };
for (const [name, meanwhile, typed] of [
  ['left, reopened and typed in', async mounted => { await leaveAndReturn(mounted); mounted.prompt().value = 'newer'; }, 'newer'],
  ['typed in', async ({ prompt }) => { prompt().value = 'newer'; }, 'newer'],
  ['left and reopened', leaveAndReturn, ''],
  ['covered by a shared channel and shown again', async ({ tray }) => {
    const open = tray.scope.promptField;
    await coverWithChannel(tray);
    tray.scope.promptField = open;
    tray.extra('closeSharedChannel')();
  }, ''],
]) {
  test(`/plan with a message in a thread ${name} meanwhile waits as its draft beside newer text, sending nothing`, async () => {
    const { sent, drafted, prompt } = await planMeanwhile(meanwhile);
    assert.deepEqual([sent, drafted], [[], [['C', 'map it out']]]);
    assert.equal(prompt().value, typed);
  });
}

test('/plan with a message, /init and /recap in a thread left alone are sent at once', async () => {
  const { sent, drafted } = await planMeanwhile(async () => {});
  assert.deepEqual([sent, drafted], [['composer C: map it out'], []]);
  for (const action of ['init', 'recap']) {
    const { tray, sent } = launchMount();
    tray.scope.slashInstruction = name => `/${name}`;
    await tray.extra('performSlashAction')(action, '', tray.state.sessions[0], tray.request());
    assert.deepEqual(sent, [`composer C: /${action}`]);
  }
});

for (const [action, text] of [['plan', 'map it out'], ['init', '/init'], ['recap', '/recap']]) {
  test(`/${action} whose thread was covered and shown again before the command started waits as its draft, sending nothing`, async () => {
    const { tray, sent } = launchMount(), drafted = [], opening = tray.request(), open = tray.scope.promptField;
    Object.assign(tray.scope, { slashInstruction: name => `/${name}`, restoreComposerDraft: (task, kept) => { drafted.push([task.id, kept]); } });
    onCall(tray, { set_task_preference: async () => ({}) });
    await coverWithChannel(tray);
    tray.scope.promptField = open;
    tray.extra('closeSharedChannel')();
    await tray.extra('performSlashAction')(action, action === 'plan' ? text : '', tray.state.sessions[0], opening);
    assert.deepEqual([sent, drafted], [[], [['C', text]]]);
  });
}

for (const [name, change, goes] of [
  ['nothing newer', () => {}, true],
  ['the same files in another order', files => { files.list = [...files.list].reverse(); }, true],
  ['a newer image', files => { files.list = [...files.list, { id: 'new' }]; }, false],
  ['a newer image still importing', files => { files.pending = true; }, false],
  ['a newer project file', (_files, state) => { state.attachments = [...state.attachments, 'new.ts']; }, false],
  ['a newer screenshot', (_files, state) => { state.browserAttachments.set('C', [{ id: 'shot' }]); }, false],
  ['a file taken away', files => { files.list = files.list.slice(1); }, false],
]) {
  test(`/plan with files attached before it and ${name} meanwhile ${goes ? 'is sent' : 'waits as the draft beside them'}`, async () => {
    const { tray, sent } = launchMount(), preference = Promise.withResolvers(), drafted = [], files = { list: [{ id: 'a' }, { id: 'b' }], pending: false };
    Object.assign(tray.scope, {
      attachments: { list: () => files.list, hasPending: () => files.pending },
      restoreComposerDraft: (task, text) => { drafted.push([task.id, text]); },
    });
    Object.assign(tray.state, { attachments: ['old.ts'], browserAttachments: new Map(), moodboardAttachments: new Map() });
    onCall(tray, { set_task_preference: () => preference.promise });
    const intent = { ...tray.extra('sendIntent')('C'), draft: '/plan map it out' };
    const planning = tray.extra('performSlashAction')('plan', 'map it out', tray.state.sessions[0], intent.opening, intent);
    change(files, tray.state);
    preference.resolve({});
    await planning;
    assert.deepEqual([sent, drafted], goes ? [['composer C: map it out'], []] : [[], [['C', 'map it out']]]);
  });
}

test('/fork with a message sends it in the fork that opened, and keeps it beside text already typed there', async () => {
  for (const typed of ['', 'newer']) {
    const { tray, sent, prompt } = launchMount(), drafted = [], select = tray.scope.openThreadRead;
    tray.scope.restoreComposerDraft = (task, text) => { drafted.push([task.id, text]); };
    tray.scope.openThreadRead = async id => { if (id === 'S') prompt().value = typed; return select(id); };
    onCall(tray, { fork_codex_task: async () => ({ id: 'S' }) });
    await tray.extra('performSlashAction')('fork', 'try again', tray.state.sessions[0], tray.request());
    assert.equal(tray.state.sessionId, 'S');
    assert.deepEqual([sent, drafted], typed ? [[], [['S', 'try again']]] : [['composer S: try again'], []]);
    assert.equal(prompt().value, typed || 'try again');
  }
});

/** An open New task D whose composer the slash command has just cleared, with the shipped leaveDraft. */
function newTaskMount() {
  const tray = draftMount({ known: ['B'], sessionId: 'D', shippedCode: planCode });
  tray.state.sessions.push({ id: 'D', draft: true, projectId: 'P' });
  tray.state.queueHolds = new Map();
  return { tray, sent: [] };
}
const newTaskListed = tray => tray.state.sessions.some(task => task.id === 'D');

test('/plan with a message in a New task left meanwhile keeps the task and its text', async () => {
  const mounted = newTaskMount(), { tray, sent } = mounted;
  const drafted = await planThenLeave(mounted, 'D');
  assert.ok(newTaskListed(tray), 'the New task is still there');
  assert.equal(tray.calls.includes('discard_draft'), false);
  assert.deepEqual(sent, []);
  assert.deepEqual(drafted, [['D', 'map it out']]);
});

test('/plan that fails in a New task left meanwhile keeps the task for its restored text', async () => {
  const mounted = newTaskMount(), { tray } = mounted;
  await assert.rejects(planThenLeave(mounted, 'D', undefined, { reject: new Error('offline') }), /offline/);
  assert.ok(newTaskListed(tray));
});

test('an untouched New task is still discarded when left, also after a /plan there finished', async () => {
  const { tray } = newTaskMount();
  onCall(tray, { set_task_preference: async () => ({}) });
  await tray.extra('performSlashAction')('plan', 'on', tray.state.sessions.find(task => task.id === 'D'), tray.request());
  await tray.manual('B');
  assert.equal(newTaskListed(tray), false);
});

const presses = {
  'GitHub task': async tray => tray.extra('startHubTask')({ projectId: 'P', prompt: 'ship', send: true }),
  Deploy: async tray => {
    let menu;
    Object.assign(tray.scope, { project: () => ({ id: 'P' }), chatTask: () => false, showChoices: async (_anchor, load) => { menu = await load(); } });
    tray.state.projectId = 'P';
    await tray.extra('showDeploy')();
    return menu.onSelect('vercel');
  },
};
for (const [name, press] of Object.entries(presses)) {
  for (const overtaken of [false, true]) {
    test(`a ${name} press ${overtaken ? 'that held its place opens its filled-in draft without sending' : 'sends its prompt'}`, async () => {
      const { tray, sent, prompt } = launchMount(), agentsKnown = slowAgents(tray);
      tray.state.sessions.push({ id: 'S', draft: true, projectId: 'P' });
      Object.assign(tray.scope, {
        draftKept: () => false, voiceDictation: { prepareSubmit: () => true, detach() {} }, github: { status: async () => {} },
        loadDeploy: async () => ({ deployItems: () => [], deployBrief: target => target }),
      });
      const list = Promise.withResolvers();
      onCall(tray, { list_sessions: () => list.promise });
      const pressing = press(tray);
      while (!tray.scope.pressInFlight) await Promise.resolve();
      if (overtaken) tray.open('X');
      agentsKnown();
      await pressing;
      if (overtaken) { assert.deepEqual(sent, []); list.resolve([...tray.state.sessions]); }
      await tray.drained();
      assert.equal(tray.state.sessionId, 'S');
      assert.ok(prompt().value);
      assert.equal(sent.length, overtaken ? 0 : 1);
    });
  }
}

const worktreeCode = shippedSource(['callForDialogOpen', '{ loadWorktrees, worktrees }']);
for (const live of [true, false]) {
  test(`a worktree dialog ${live ? 'still open opens its task' : 'closed just after its task was created gives its turn back'}`, async () => {
    const options = {}, tray = mount({ known: ['C'], sessionId: 'C', shippedCode: worktreeCode, scope: { createLazyWorktrees: (_, given) => Object.assign(options, given) } });
    tray.scope.dialogOpens = new WeakMap();
    tray.scope.dialogEl = () => ({ open: true, firstElementChild: { isConnected: true } });
    onCall(tray, { create_worktree: async () => ({ id: 'W' }) });
    tray.open('A');
    const created = await options.call('create_worktree');
    await options.afterCreate(created, live, true);
    tray.list(0, 'A', 'C', 'W');
    await tray.drained();
    assert.deepEqual(tray.selected, [live ? 'W' : 'A']);
  });
}

// Last: the controller replaces the global document.
for (const [name, typed, end, kept] of [
  ['is transcribed', '', 'speech', 'map it out\nA dictated draft.'],
  ['is transcribed after typed text', 'Then', 'speech', 'map it out\nThen A dictated draft.'],
  ['is cancelled', '', 'cancel', 'map it out'],
  ['fails', '', 'error', 'map it out'],
]) {
  test(`/plan with a message that resolves while dictation records waits for it, and is the draft once it ${name}`, async () => {
    const { tray, sent } = launchMount(), preference = Promise.withResolvers(), h = await controller({ thread: () => 'C' });
    h.prompt.dataset.sessionId = 'C';
    Object.assign(tray.scope, {
      promptField: () => h.prompt, voiceDictation: h.voice, loadVoiceDictation: async () => h.voice,
      restoreComposerDraft: (_task, text) => { h.prompt.value = [text, h.prompt.value].filter(Boolean).join('\n'); },
    });
    onCall(tray, { set_task_preference: () => preference.promise });
    const planning = tray.extra('performSlashAction')('plan', 'map it out', tray.state.sessions[0], tray.request());
    h.prompt.value = typed; h.prompt.setSelectionRange(typed.length, typed.length);
    await h.start(); h.event({ phase: 'recording' });
    preference.resolve({});
    await planning; await settle();
    assert.equal(h.prompt.value, typed, 'the locked field is untouched');
    if (end === 'cancel') h.click('cancel');
    else {
      h.click('stop'); await settle();
      assert.equal(h.prompt.value, typed, 'the transcript goes in first');
      if (end === 'error') h.result.reject(new Error('offline')); else h.result.resolve({ captureId: 'c', text: 'A dictated draft.' });
    }
    await settle();
    assert.deepEqual([h.prompt.value, sent], [kept, []]);
  });
}

for (const action of ['fast', 'plan']) test(`/${action} finishing leaves a pending /plan in its New task`, async () => {
  const { tray, sent } = newTaskMount(), task = tray.state.sessions.find(item => item.id === 'D');
  const first = Promise.withResolvers(), second = Promise.withResolvers(), calls = [first, second];
  onCall(tray, { set_task_preference: () => calls.shift().promise });
  let carried;
  tray.state.drafts.carry = (id, text) => { if (id === 'D') carried = text; };
  tray.scope.restoreComposerDraft = (target, text) => tray.state.drafts.set(target.id, text);
  tray.scope.send = async () => { sent.push('sent'); };
  tray.scope.promptField = () => ({ dataset: { sessionId: tray.state.sessionId }, value: '' });
  tray.scope.voiceDictation.prepareSubmit = () => true;
  const command = tray.extra('performSlashAction');
  const earlier = command(action, action === 'fast' ? 'on' : 'earlier', task, tray.request());
  const planning = command('plan', 'first', task, tray.request());
  first.resolve({}); await earlier;
  const saved = carried;
  await tray.manual('B');
  second.resolve({}); await planning;
  assert.ok(newTaskListed(tray));
  assert.equal(tray.calls.includes('discard_draft'), false);
  assert.equal(saved, '/plan first');
  assert.equal(carried, undefined);
  assert.deepEqual(sent, action === 'fast' ? [] : ['sent']);
  assert.deepEqual([...tray.state.drafts], [['D', 'first']]);
});

for (const phase of ['review', 'error']) test(`/plan resolving during dictation ${phase} stays in the draft`, async () => {
  const { tray, sent } = launchMount(), preference = Promise.withResolvers(), h = await controller({ thread: () => 'C' });
  h.prompt.dataset.sessionId = 'C';
  Object.assign(tray.scope, {
    promptField: () => h.prompt, voiceDictation: h.voice, loadVoiceDictation: async () => h.voice,
    restoreComposerDraft: (_task, text) => { h.prompt.value = text; },
  });
  onCall(tray, { set_task_preference: () => preference.promise });
  const planning = tray.extra('performSlashAction')('plan', 'first', tray.state.sessions[0], tray.request());
  await h.start(); h.event({ phase: 'recording' }); h.click('stop'); await settle();
  h.voice.draftCleared();
  if (phase === 'review') h.result.resolve({ captureId: 'c', text: 'speech' });
  else h.result.reject(new Error('offline'));
  await settle();
  assert.equal(h.pill.dataset.phase, phase);
  preference.resolve({}); await planning;
  assert.deepEqual([sent, h.prompt.value], [[], 'first']);
  h.prompt.setSelectionRange(5, 5);
  h.click(phase === 'review' ? 'insert' : 'cancel'); await settle();
  assert.equal(h.prompt.value, phase === 'review' ? 'first speech' : 'first');
});
