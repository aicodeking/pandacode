import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks, stripTypeScriptTypes } from 'node:module';

const hooks = registerHooks({
  resolve: (name, context, next) => next(/^\.\.?\/[\w/-]+$/.test(name) ? `${name}.ts` : name, context),
  load(url, context, next) {
    if (url.endsWith('.css')) return { format: 'module', source: '', shortCircuit: true };
    if (url.endsWith('/btw-panel.ts')) return {
      format: 'module', shortCircuit: true,
      source: stripTypeScriptTypes(readFileSync(new URL(url), 'utf8'), { mode: 'transform' }),
    };
    if (url.endsWith('/bridge.ts')) return { format: 'module', source: 'export const call = (...args) => globalThis.__btwQueueCall(...args), webMode = false;', shortCircuit: true };
    if (url.endsWith('/message-queue.ts')) return { format: 'module', source: 'export const onQueueReorder = () => {};', shortCircuit: true };
    if (url.endsWith('/remote-target.ts')) return { format: 'module', source: 'export const remoteStart = () => globalThis.__btwRemoteStart;', shortCircuit: true };
    if (url.endsWith('/usage-limit.ts')) return { format: 'module', source: 'export const limitActive = () => false;', shortCircuit: true };
    if (url.endsWith('/dom.ts')) return { format: 'module', source: 'export const escape = x => x, icon = () => "", isImeKey = () => false, markdownCache = {}, markdownHtml = () => {};', shortCircuit: true };
    if (url.endsWith('/file-mentions.ts')) return { format: 'module', source: 'export const mountFileMentions = () => {};', shortCircuit: true };
    if (url.endsWith('/slash-commands.ts')) return { format: 'module', source: 'export const mountSlashCommands = () => {};', shortCircuit: true };
    if (url.endsWith('/transcript-view-memory.ts')) return { format: 'module', source: 'export const noteBtwSession = () => {};', shortCircuit: true };
    return next(url, context);
  },
});
const { BtwPanel } = await import('../src/btw-panel.ts');
const { createDraftRestoreLedger } = await import('../src/response-handoff.ts');
const { createQueueOps } = await import('../src/message-queue-ops.ts');
const { parseBtw } = await import('../src/btw.ts');
hooks.deregister();

for (const texts of [['first', 'second'], ['same', 'same']]) {
  for (const order of [[0, 1], [1, 0]]) {
    for (const draft of ['', 'newer words']) {
      test(`restores ${texts.join(', ')} in submission order when rejection order is ${order} with draft ${JSON.stringify(draft)}`, async () => {
        const pending = [], drafts = new Map();
        const panel = new BtwPanel({
          committedDrafts: createDraftRestoreLedger(),
          mainId: () => 'main', generation: () => 0, side: () => ({ session: { id: 'side' } }),
          fullPrompt: () => null, running: () => true, sendBlocked: () => false,
          draft: id => drafts.get(id) ?? '', setDraft: (id, text) => drafts.set(id, text),
          queue: () => new Promise((_, reject) => pending.push(reject)), report: () => {},
        });
        const field = { value: '', isConnected: true, selectionStart: 0, selectionEnd: 0, setSelectionRange() {} };
        panel.root = { isConnected: true };
        panel.binding = { mainId: 'main', key: 'side', field };
        panel.resize = () => {}; panel.refresh = () => {};
        for (const text of texts) { field.value = text; panel.submit(field, false); }
        field.value = draft;
        for (const index of order) {
          pending[index](new Error('rejected'));
          await Promise.resolve();
        }
        assert.equal(field.value, [...texts, ...(draft ? [draft] : [])].join('\n'));
        assert.equal(drafts.get('side'), field.value);
      });
    }
  }
}

for (const texts of [['first', 'second'], ['same', 'same']]) {
  for (const order of [[0, 1], [1, 0]]) {
    for (const draft of ['', 'newer words']) {
      test(`panel and full view share restore order: ${texts}, rejections ${order}, draft ${JSON.stringify(draft)}`, async () => {
        const pending = [], drafts = new Map(), committedDrafts = createDraftRestoreLedger();
        let full;
        const panel = new BtwPanel({
          committedDrafts,
          mainId: () => 'main', generation: () => 0, side: () => ({ session: { id: 'side' } }),
          fullPrompt: () => full, running: () => true, sendBlocked: () => false,
          draft: id => drafts.get(id) ?? '', setDraft: (id, text) => drafts.set(id, text),
          queue: () => new Promise((_, reject) => pending.push(reject)), report: () => {},
          resizeFullPrompt: () => {},
        });
        const field = { value: texts[0], isConnected: true, selectionStart: 0, selectionEnd: 0, setSelectionRange() {} };
        panel.root = { isConnected: true };
        panel.binding = { mainId: 'main', key: 'side', field };
        panel.resize = () => {}; panel.refresh = () => {};
        panel.submit(field, false);
        // Opening the full view commits its next submission to the same session.
        full = { ...field, dataset: { sessionId: 'side' }, value: draft };
        const fullSubmission = committedDrafts.note('side', texts[1]);
        for (const index of order) {
          if (index === 0) { pending[0](new Error('rejected')); await Promise.resolve(); }
          else full.value = committedDrafts.restore('side', texts[1], full.value, fullSubmission).text;
        }
        assert.equal(full.value, [...texts, ...(draft ? [draft] : [])].join('\n'));
      });
    }
  }
}

test('submission ids place an identical full-view draft after the intervening panel draft', () => {
  const ledger = createDraftRestoreLedger();
  ledger.note('side', 'same');
  const panel = ledger.note('side', 'middle');
  const full = ledger.note('side', 'same');
  assert.ok(panel < full);
  const current = ledger.restore('side', 'same', '', full).text;
  assert.equal(ledger.restore('side', 'middle', current, panel).text, 'middle\nsame');
});

test('linking a staged first send preserves its place before full-view submissions', () => {
  const ledger = createDraftRestoreLedger(), staging = {};
  const first = ledger.note(staging, 'first');
  ledger.link(staging, 'side');
  const second = ledger.note('side', 'second');
  const current = ledger.restore('side', 'second', 'newer words', second).text;
  assert.equal(ledger.restore('side', 'first', current, first).text, 'first\nsecond\nnewer words');
});

test('editing away an earlier restoration keeps subsequent rejected drafts in order', () => {
  const ledger = createDraftRestoreLedger();
  const ids = ['first', 'second', 'third'].map(text => ledger.note('side', text));
  ledger.restore('side', 'first', '', ids[0]);
  const current = ledger.restore('side', 'second', 'edited draft', ids[1]).text;
  assert.equal(ledger.restore('side', 'third', current, ids[2]).text, 'second\nthird\nedited draft');
});

// Run the production composer entry points without booting the workspace.
function mainFunction(name, bindings) {
  const source = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  const start = source.indexOf(`async function ${name}(`) >= 0 ? source.indexOf(`async function ${name}(`) : source.indexOf(`function ${name}(`);
  assert.ok(start >= 0, name);
  const body = stripTypeScriptTypes(source.slice(start, source.indexOf('\n}', start) + 2), { mode: 'transform' });
  return new Function(...Object.keys(bindings), `${body}; return ${name};`)(...Object.values(bindings));
}

for (const failure of ['request', 'event before reply', 'event after reply', 'remote refusal', 'remote starting']) {
  test(`panel queues and full-view steer retain submission identity through ${failure} and a rejected fallback`, async () => {
    const ledger = createDraftRestoreLedger(), drafts = new Map(), pending = [];
    const session = { id: 'side' };
    let full, rejectSteer, resolveSteer, rejectQueue, queueWork;
    globalThis.__btwRemoteStart = failure === 'remote starting' ? { stage: 'starting', device: 'Other Mac' } : undefined;
    globalThis.__btwQueueCall = command => {
      if (command === 'steer_task') return new Promise((resolve, reject) => { resolveSteer = resolve; rejectSteer = reject; });
      assert.equal(command, 'queue_add');
      queueWork = new Promise((_, reject) => { rejectQueue = reject; });
      return queueWork;
    };
    const state = { sessionId: 'side', sessions: [session], messages: [], queueEditing: new Map(), queues: new Map() };
    const panel = new BtwPanel({
      committedDrafts: ledger, mainId: () => 'main', generation: () => 0, side: () => ({ session }),
      fullPrompt: () => full, running: () => true, sendBlocked: () => false,
      draft: id => drafts.get(id) ?? '', setDraft: (id, text) => drafts.set(id, text),
      queue: () => new Promise((_, reject) => pending.push(reject)), report: () => {}, resizeFullPrompt: () => {},
    });
    const field = { value: '', isConnected: true, selectionStart: 0, selectionEnd: 0, setSelectionRange() {} };
    panel.root = { isConnected: true }; panel.binding = { mainId: 'main', key: 'side', field };
    panel.resize = () => {}; panel.refresh = () => {};
    for (const text of ['same', 'middle']) { field.value = text; panel.submit(field, false); }
    full = { ...field, dataset: { sessionId: 'side' }, value: 'same' };
    const ops = createQueueOps({
      state, deletedSessions: new Set(), teams: new Map(), sendFirst: new Map(),
      btw: () => ({ sent() {}, unsent() {}, event() {}, refresh() {} }),
      sentPrompt: () => ({ id: -1, role: 'user', content: 'same' }),
      renderTranscript() {}, renderComposer() {}, dropMirrorPrompt() {}, notify() {}, notifyError() {},
      remoteRefusal: () => failure === 'remote refusal',
      restoreComposer: (s, text, _items, _paths, id) => { full.value = ledger.restore(s.id, text, full.value, id).text; },
    });
    const composerState = { attachments: [], browserAttachments: new Map(), moodboardAttachments: new Map(), drafts: { beginSubmission: () => () => {} } };
    const steer = mainFunction('steerDraft', {
      state: composerState,
      hasQueueAttachments: mainFunction('hasQueueAttachments', { state: composerState }),
      sidebarBots: [], teams: new Map(), isRunning: () => true,
      beginComposerSubmit: mainFunction('beginComposerSubmit', { state: composerState, voiceDictation: { beginSubmit: () => () => {} } }),
      clearComposerNote() {}, renderComposer() {},
      clearComposerDraft: () => { const id = ledger.note('side', full.value); full.value = ''; return id; },
      steerOrQueue: ops.steerOrQueue,
    });
    globalThis.document = { querySelector: () => full };
    const work = steer(session, 'same', []);
    if (failure === 'request' || failure === 'remote refusal') rejectSteer(new Error('Steer rejected'));
    if (failure.startsWith('event')) {
      if (failure === 'event after reply') { resolveSteer({ id: 'steer' }); await work; }
      ops.steerEvent({ sessionId: 'side', text: 'same', data: { id: 'steer', status: 'failed' } });
      if (failure === 'event before reply') resolveSteer({ id: 'steer' });
    }
    await Promise.resolve(); await Promise.resolve();
    if (failure !== 'remote refusal') {
      assert.ok(rejectQueue, 'fallback queue was attempted');
      rejectQueue(new Error('Queue rejected'));
    }
    await work;
    if (queueWork) await queueWork.catch(() => {});
    await Promise.resolve(); await Promise.resolve();
    assert.equal(full.value, 'same');
    for (const i of [1, 0]) { pending[i](new Error('Queue rejected')); await Promise.resolve(); }
    assert.equal(full.value, 'same\nmiddle\nsame');
    globalThis.__btwRemoteStart = undefined;
  });
}

test('panel steer carries the original slash draft and submission id to its host', async () => {
  const ledger = createDraftRestoreLedger();
  let submitted;
  const panel = new BtwPanel({
    committedDrafts: ledger, mainId: () => 'main', generation: () => 0, side: () => ({ session: { id: 'side' } }),
    fullPrompt: () => null, running: () => true, sendBlocked: () => false,
    draft: () => '', setDraft() {}, steer: (...args) => { submitted = args; return Promise.resolve(); },
  });
  const field = { value: '  /btw same  ', isConnected: true };
  panel.root = { isConnected: true }; panel.binding = { mainId: 'main', key: 'side', field };
  panel.resize = () => {}; panel.refresh = () => {};
  panel.submit(field, true);
  assert.equal(submitted[1], 'same');
  assert.equal(submitted[2], '  /btw same  ');
  assert.equal(typeof submitted[3], 'number');
});

test('main-composer /btw failures restore in submission order before newer typing', async () => {
  const ledger = createDraftRestoreLedger(), pending = [], work = [];
  const field = { value: '' }, session = { id: 'main' };
  const drafts = Object.assign(new Map(), { beginSubmission: () => () => {}, clearText(id) { this.delete(id); } });
  const submit = mainFunction('btwFromComposer', {
    document: { querySelector: () => field }, session: () => session, parseBtw, btwRefusal: () => '',
    attachments: { list: () => [] }, state: { attachments: [], browserAttachments: new Map(), moodboardAttachments: new Map(), drafts },
    voiceDictation: { draftCleared() {}, submit: fn => fn() }, resizePrompt() {}, openBtw() {},
    committedDrafts: ledger, btwPanel: { focus() {} },
    sendBtw: () => new Promise((_, reject) => pending.push(reject)), run: promise => work.push(promise.catch(() => {})),
    restoreComposerDraft: (s, text, id) => { field.value = ledger.restore(s.id, text, field.value, id).text; },
  });
  for (const text of ['/btw first', '/btw second']) { field.value = text; assert.equal(submit(), true); }
  field.value = 'newer words';
  pending[0](new Error('Rejected')); await work[0];
  pending[1](new Error('Rejected')); await work[1];
  assert.equal(field.value, '/btw first\n/btw second\nnewer words');
});

test('unlinked updates allocate no unlinkedDrafts entry until there is text or a send to keep', async () => {
  let mainId = 'main-1', rejectSend;
  const input = {
    value: '', placeholder: '', isConnected: true, selectionStart: 0, selectionEnd: 0,
    setSelectionRange() {}, setAttribute() {},
  };
  const emptyNode = () => ({ hidden: false, textContent: '', title: '', dataset: {}, innerHTML: '', firstChild: null, contains: () => false, querySelector: () => null, querySelectorAll: () => [] });
  const region = emptyNode(), above = emptyNode(), toolbar = emptyNode(), head = emptyNode(), empty = emptyNode();
  const log = { ...emptyNode(), scrollTop: 0, scrollHeight: 0, querySelector: sel => sel === '.btw-stream-region' ? region : null };
  const root = {
    isConnected: true,
    querySelector: sel => {
      if (sel === '.btw-input') return input;
      if (sel === '.btw-transcript') return log;
      if (sel === '.btw-head') return head;
      if (sel === '.btw-empty') return empty;
      if (sel === '.btw-above') return above;
      if (sel === '.btw-toolbar') return toolbar;
      return null;
    },
  };
  const panel = new BtwPanel({
    committedDrafts: createDraftRestoreLedger(),
    mainId: () => mainId, generation: () => 0, side: () => undefined,
    fullPrompt: () => null, running: () => false, sendBlocked: () => false,
    draft: () => '', setDraft() {}, aboveHtml: () => '', toolsHtml: () => '', menuBusy: () => false,
    send: () => new Promise((_, reject) => { rejectSend = reject; }), report() {},
  });
  panel.root = root;
  panel.resize = () => {}; panel.refresh = () => {};

  for (const id of ['main-1', 'main-2', 'main-3']) {
    mainId = id;
    panel.update();
    panel.update();
  }
  assert.equal(panel.unlinkedDrafts.size, 0, 'browsing unlinked threads stores no empty draft');

  mainId = 'main-2';
  panel.update();
  panel.writeDraft(panel.binding.key, 'staged side question');
  assert.equal(panel.unlinkedDrafts.size, 1);
  assert.equal(panel.hasUnlinkedDraft('main-2'), true);

  mainId = 'main-1';
  panel.update();
  assert.equal(input.value, '');
  assert.equal(panel.unlinkedDrafts.size, 1);

  mainId = 'main-2';
  panel.update();
  assert.equal(input.value, 'staged side question');
  panel.writeDraft(panel.binding.key, '');
  assert.equal(panel.unlinkedDrafts.size, 0, 'emptying the draft drops the entry');

  input.value = 'first side send';
  panel.submit(input, false);
  assert.equal(panel.unlinkedDrafts.size, 1, 'an in-flight send keeps its unlinked entry');
  mainId = 'main-3';
  panel.update();
  rejectSend(new Error('send failed'));
  await Promise.resolve();
  await Promise.resolve();
  assert.equal(panel.unlinkedDrafts.size, 1);
  assert.equal(panel.unlinkedDrafts.get('main-2')?.text, 'first side send');
});
