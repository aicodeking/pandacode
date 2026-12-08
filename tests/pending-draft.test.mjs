import test from 'node:test';
import assert from 'node:assert/strict';
import { createPendingDrafts } from '../src/pending-draft.ts';

function harness() {
  const log = [];
  const state = { view: 'conversation', sharedChannelId: null, sessionId: 'old', generation: 3, sessions: [], drafts: new Map() };
  const deps = {
    prefix: 'pending-draft:', state, isBotProject: id => id === 'bot', deleted: () => false, taskCreation: () => undefined, threadLoading: () => false,
    session: () => undefined, promptField: () => null, run: () => {}, seedEmpty: id => log.push(['seed', id]), clearTeam: id => log.push(['team', id]),
    select: async id => { log.push(['select', id]); }, moveAttachments: (a, b) => log.push(['move', a, b]), moveSideDraft: (a, b) => log.push(['side', a, b]),
    paintChrome: () => {}, resetView: () => {}, showWelcome: () => {}, drawComposer: () => {}, readBootCaret: () => null, adoptBootField: () => false, bindPrompt: () => {},
  };
  return { log, state, drafts: createPendingDrafts(deps) };
}

test('opening a placeholder lists it first, seeds it empty and records the handoff', () => {
  const { log, state, drafts } = harness();
  state.sessions = [{ id: 'x' }];
  const pending = drafts.openPendingDraft('p', 'claude', 'm', null);
  assert.equal(pending.id, 'pending-draft:1');
  assert.equal(pending.previousId, 'old');
  assert.equal(state.sessions[0].id, pending.id);
  assert.equal(drafts.handoff(), pending);
  assert.deepEqual(log, [['seed', pending.id], ['team', pending.id], ['select', pending.id]]);
});

test('a retried placeholder takes the failed one\'s attachments and typed text', () => {
  const { log, state, drafts } = harness();
  const retry = { id: 'r', projectId: 'p', provider: 'claude', typed: 'hello' };
  drafts.retryDrafts.set('r', retry);
  assert.equal(drafts.retryDraftForProject('p'), retry);
  const pending = drafts.openPendingDraft('p', 'claude', 'm', null, retry);
  assert.equal(drafts.retryDrafts.size, 0);
  assert.equal(state.drafts.get(pending.id), 'hello');
  assert.deepEqual(log.slice(0, 2), [['move', 'r', pending.id], ['side', 'r', pending.id]]);
});

test('the paint gate and the flush follow the handoff', () => {
  const { state, drafts } = harness();
  assert.equal(drafts.canPaintDraftFirst('p'), true);
  assert.equal(drafts.canPaintDraftFirst('bot'), false);
  state.view = 'board';
  assert.equal(drafts.canPaintDraftFirst('p'), false);
  const pending = drafts.openPendingDraft('p', 'claude', 'm', null);
  assert.equal(drafts.flushPendingDraftPaint(pending.id), false, 'nothing waiting on a frame');
  let flushed = 0;
  pending.flushDraftPaint = () => { flushed++; };
  assert.equal(drafts.pendingDraftPaintActive(pending.id), true);
  assert.equal(drafts.flushPendingDraftPaint(pending.id), true);
  assert.equal(flushed, 1);
  assert.equal(drafts.flushPendingDraftPaint('other'), false);
});
