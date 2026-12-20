import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { stripTypeScriptTypes } from 'node:module';
import test from 'node:test';
import ts from 'typescript';

// Runs the shipped menu bar listener (src/main.ts, `tray-open-session`) without starting the full app in Node.
const source = ts.createSourceFile('main.ts', readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8'), ts.ScriptTarget.Latest, true);
function trayListenerSource() {
  const found = [];
  const visit = node => {
    if (ts.isVariableStatement(node) && node.declarationList.declarations.some(item => item.name.getText(source) === 'trayOpenGen')) found.push(node);
    if (ts.isIfStatement(node) && node.getText(source).includes("'tray-open-session'") && !ts.isBlock(node.thenStatement)) found.push(node);
    ts.forEachChild(node, visit);
  };
  visit(source);
  assert.equal(found.length, 2, 'main.ts has the generation counter and one tray-open-session listener');
  return stripTypeScriptTypes(found.map(node => node.getText(source)).join('\n'));
}
const code = trayListenerSource();

function mount({ webMode = false, known = [], subscribed = Promise.resolve(() => undefined) } = {}) {
  const runs = [], reloads = [], selected = [], calls = [];
  const state = { view: 'board', boardPanel: false, sessions: known.map(id => ({ id })) };
  let open;
  const scope = {
    webMode, state,
    run: work => { runs.push(work); },
    subscribe: (name, callback) => { assert.equal(name, 'tray-open-session'); open = callback; return subscribed; },
    call: name => { calls.push(name); return Promise.resolve(); },
    reloadSessions: () => new Promise(resolve => { reloads.push(resolve); }),
    selectSession: async (id, focusComposer) => { selected.push([id, focusComposer]); },
  };
  new Function(...Object.keys(scope), code)(...Object.values(scope));
  return { state, reloads, selected, calls, open: id => open(id), settled: () => Promise.all(runs) };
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
