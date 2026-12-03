import test from 'node:test';
import assert from 'node:assert/strict';

const memory = new Map();
globalThis.localStorage = { getItem: key => memory.get(key) ?? null, setItem: (key, value) => memory.set(key, String(value)), removeItem: key => memory.delete(key) };
const checks = await import('../src/turn-checks.ts');

const failed = { checked: true, name: 'npm test', ok: false, output: '3 tests failed' };
const passed = { checked: true, name: 'npm test', ok: true, output: '' };
const noPlan = { checked: false, reason: 'no fast check' };

test('the toggle stays off until the user turns it on', () => {
  memory.clear();
  assert.equal(checks.enabled(), false);
  checks.setEnabled(true);
  assert.equal(checks.enabled(), true);
  checks.setEnabled(false);
  assert.equal(checks.enabled(), false);
});

test('one repair per run: a queued repair, then silence until a manual send', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const queued = [];
  const context = id => ({
    call: async (command, args) => { calls.push(command); return command === 'queue_add' ? { id: 'entry' } : (id === 'broken' ? failed : passed); },
    task: { id },
    isTeam: false,
    isBot: false,
    isRunning: false,
    queued: 0,
    onQueued: queuedId => queued.push(queuedId),
    onError: error => { throw error; },
  });

  // A failing check queues exactly one repair and starts the task on it.
  await checks.afterRun('broken', context('broken'));
  assert.deepEqual(calls, ['run_turn_checks', 'queue_add']);
  assert.deepEqual(queued, ['broken']);

  // The repair turn fails its own check: no second repair, no loop.
  calls.length = 0; queued.length = 0;
  await checks.afterRun('broken', context('broken'));
  assert.deepEqual(calls, ['run_turn_checks']);
  assert.deepEqual(queued, []);

  // A manual send restarts the budget; the next failure repairs again.
  checks.noteManualSend('broken');
  calls.length = 0; queued.length = 0;
  await checks.afterRun('broken', context('broken'));
  assert.deepEqual(calls, ['run_turn_checks', 'queue_add']);

  // A passing check also clears the budget for the next run.
  calls.length = 0;
  await checks.afterRun('fine', context('fine'));
  assert.deepEqual(calls, ['run_turn_checks']);
  checks.noteManualSend('fine');
  calls.length = 0;
  await checks.afterRun('fine', context('fine'));
  assert.deepEqual(calls, ['run_turn_checks']);
});

test('guards: off, teams, bots, running tasks and occupied queues never run checks', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const base = { call: async () => failed, task: { id: 't' }, isTeam: false, isBot: false, isRunning: false, queued: 0, onQueued: () => {}, onError: () => { throw new Error('unexpected'); } };
  const seen = [];
  await checks.afterRun('t', { ...base, call: async command => { if (command === 'run_turn_checks') seen.push('run'); return failed; } });
  assert.deepEqual(seen, ['run']);

  for (const broken of [
    { ...base, task: undefined },
    { ...base, isTeam: true },
    { ...base, isBot: true },
    { ...base, isRunning: true },
    { ...base, queued: 2 },
  ]) {
    seen.length = 0;
    await checks.afterRun('t', broken);
    assert.deepEqual(seen, [], JSON.stringify(broken));
  }

  memory.set('pandacode.turnChecks', 'false');
  seen.length = 0;
  await checks.afterRun('t', base);
  assert.deepEqual(seen, [], 'the toggle off skips everything');
});

test('the repair prompt names the check and carries the native output tail', () => {
  const prompt = checks.repairPrompt(failed);
  assert.match(prompt, /Project checks failed after your last turn \(npm test\)/);
  assert.match(prompt, /```\n3 tests failed\n```/);
  assert.equal(checks.repairPrompt({ checked: true, name: 'cargo check', ok: false, output: '' }), 'Project checks failed after your last turn (cargo check). Fix the failures before anything else; do not start new work.');
  assert.equal(checks.repairPrompt(noPlan), 'Project checks failed after your last turn (project checks). Fix the failures before anything else; do not start new work.');
});

test('shouldRepair is the pure gate behind the flow', () => {
  assert.equal(checks.shouldRepair({ on: true, report: failed, alreadyRepaired: false }), true);
  assert.equal(checks.shouldRepair({ on: false, report: failed, alreadyRepaired: false }), false);
  assert.equal(checks.shouldRepair({ on: true, report: failed, alreadyRepaired: true }), false);
  assert.equal(checks.shouldRepair({ on: true, report: passed, alreadyRepaired: false }), false);
  assert.equal(checks.shouldRepair({ on: true, report: noPlan, alreadyRepaired: false }), false);
});

test('late results are dropped when the task moved on during the check', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  for (const [label, change] of [
    ['running', state => { state.running = true; }],
    ['queued', state => { state.queued = 1; }],
    ['setting off', () => memory.set('pandacode.turnChecks', 'false')],
    ['manual send', () => checks.noteManualSend('late')],
  ]) {
    memory.set('pandacode.turnChecks', 'true');
    const state = { running: false, queued: 0 };
    const calls = [];
    await checks.afterRun('late', {
      call: async command => { calls.push(command); if (command === 'run_turn_checks') { change(state); return failed; } return {}; },
      task: { id: 'late' }, isTeam: false, isBot: false,
      isRunning: () => state.running, queued: () => state.queued,
      onQueued: () => assert.fail(label), onError: error => { throw error; },
    });
    assert.deepEqual(calls, ['run_turn_checks'], label);
  }
});

test('plan and read-only tasks are never checked, including a mode change mid-check', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const base = { task: { id: 'p' }, isTeam: false, isBot: false, isRunning: false, queued: 0, onQueued: () => {}, onError: error => { throw error; } };
  for (const mode of ['plan', 'read-only']) {
    const calls = [];
    await checks.afterRun('p', { ...base, mode, call: async command => { calls.push(command); return failed; } });
    assert.deepEqual(calls, [], mode);
  }
  let mode = 'auto';
  const calls = [];
  await checks.afterRun('p', { ...base, mode: () => mode, call: async command => { calls.push(command); mode = 'plan'; return failed; } });
  assert.deepEqual(calls, ['run_turn_checks']);
});

const skippedBusy = { checked: false, reason: 'Wait for the agent to finish first.', skipped: 'Wait for the agent to finish first.' };
const skippedOp = { checked: false, reason: 'Wait for the active operation in this folder to finish first.', skipped: 'Wait for the active operation in this folder to finish first.' };

test('pure helpers: checkoutKey, decideSkip and pendingRetriesForFolder', () => {
  assert.equal(checks.checkoutKey(undefined), '');
  assert.equal(
    checks.checkoutKey({ id: 'a', projectId: 'p1', worktreePath: null }, '/repo/'),
    checks.checkoutKey({ id: 'b', projectId: 'p2', worktreePath: null }, '/repo'),
  );
  assert.notEqual(
    checks.checkoutKey({ id: 'a', projectId: 'p1', worktreePath: null }, '/repo'),
    checks.checkoutKey({ id: 'b', projectId: 'p1', worktreePath: '/repo-wt' }, '/repo'),
  );
  assert.notEqual(
    checks.checkoutKey({ id: 'a', projectId: 'p1', worktreePath: null }, '/repo'),
    checks.checkoutKey({ id: 'b', projectId: 'p1', worktreePath: null, remoteDevice: { id: 'mac-2' } }, '/repo'),
  );
  assert.equal(checks.checkoutKey({ id: 'a', projectId: 'p1' }), 'project:p1');
  assert.equal(checks.checkoutKey({ id: 'a' }), 'session:a');

  assert.deepEqual(checks.decideSkip({ isRetry: false, alreadyPendingInFolder: false }), { rememberPending: true, notify: true });
  assert.deepEqual(checks.decideSkip({ isRetry: false, alreadyPendingInFolder: true }), { rememberPending: true, notify: false });
  assert.deepEqual(checks.decideSkip({ isRetry: true, alreadyPendingInFolder: false }), { rememberPending: false, notify: false });
  assert.deepEqual(checks.decideSkip({ isRetry: true, alreadyPendingInFolder: true }), { rememberPending: false, notify: false });

  const entries = [
    { sessionId: 'a', folder: 'path:/repo', retrying: false },
    { sessionId: 'b', folder: 'path:/repo', retrying: true },
    { sessionId: 'c', folder: 'path:/other', retrying: false },
    { sessionId: 'd', folder: 'path:/repo', retrying: false },
  ];
  assert.deepEqual(checks.pendingRetriesForFolder({ on: false, folder: 'path:/repo', folderBusy: false, pending: entries }), []);
  assert.deepEqual(checks.pendingRetriesForFolder({ on: true, folder: '', folderBusy: false, pending: entries }), []);
  assert.deepEqual(checks.pendingRetriesForFolder({ on: true, folder: 'path:/repo', folderBusy: true, pending: entries }), []);
  assert.deepEqual(checks.pendingRetriesForFolder({ on: true, folder: 'path:/repo', folderBusy: false, pending: entries }), ['a', 'd']);
});

test('skipped check shows one notice per pending folder, dedupes sibling skips, and retries once when the folder frees', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const notices = [];
  const calls = [];
  const queued = [];
  const reports = new Map([
    ['s1', [skippedBusy, failed]],
    ['s2', [skippedBusy, passed]],
    ['other', [skippedBusy]],
  ]);
  const makeCtx = (id, folder) => ({
    call: async command => {
      calls.push([id, command]);
      if (command === 'queue_add') return { id: 'q' };
      return reports.get(id).shift() ?? passed;
    },
    task: { id, projectId: folder },
    folder,
    isTeam: false,
    isBot: false,
    isRunning: false,
    queued: 0,
    onQueued: sessionId => queued.push(sessionId),
    onSkipped: reason => notices.push([id, reason]),
    onError: error => { throw error; },
  });

  // First skip in folder F notifies once and marks s1 pending.
  await checks.afterRun('s1', makeCtx('s1', 'path:/repo'));
  assert.deepEqual(notices, [['s1', skippedBusy.skipped]]);
  assert.equal(checks.hasPending('s1'), true);

  // Second skip in the same folder while s1 is pending adds no second notice.
  await checks.afterRun('s2', makeCtx('s2', 'path:/repo'));
  assert.deepEqual(notices, [['s1', skippedBusy.skipped]]);
  assert.equal(checks.hasPending('s2'), true);

  // A different folder still gets its own single notice.
  await checks.afterRun('other', makeCtx('other', 'path:/other'));
  assert.deepEqual(notices, [['s1', skippedBusy.skipped], ['other', skippedBusy.skipped]]);

  // While another task still runs in path:/repo, retryFolder waits without burning retries.
  calls.length = 0;
  await checks.retryFolder('path:/repo', true, id => makeCtx(id, 'path:/repo'));
  assert.deepEqual(calls, []);
  assert.equal(checks.hasPending('s1'), true);
  assert.equal(checks.hasPending('s2'), true);

  // Once path:/repo frees, both pending sessions retry and behave as normal (s1 queues one repair, s2 passes).
  await checks.retryFolder('path:/repo', false, id => makeCtx(id, 'path:/repo'));
  assert.deepEqual(calls, [['s1', 'run_turn_checks'], ['s2', 'run_turn_checks'], ['s1', 'queue_add']]);
  assert.deepEqual(queued, ['s1']);
  assert.equal(checks.hasPending('s1'), false);
  assert.equal(checks.hasPending('s2'), false);
  assert.equal(checks.hasPending('other'), true);

  // Clean up other folder state.
  checks.forgetSession('other');
  assert.equal(checks.hasPending('other'), false);
});

test('retry gives up after one skipped retry without a second notice, and honours repair-once', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const notices = [];
  const calls = [];
  const makeCtx = (id, report) => ({
    call: async command => { calls.push([id, command]); return command === 'queue_add' ? { id: 'q' } : report; },
    task: { id },
    folder: 'path:/giveup',
    isTeam: false,
    isBot: false,
    isRunning: false,
    queued: 0,
    onQueued: () => {},
    onSkipped: reason => notices.push(reason),
    onError: error => { throw error; },
  });

  await checks.afterRun('g1', makeCtx('g1', skippedOp));
  assert.deepEqual(notices, [skippedOp.skipped]);
  assert.equal(checks.hasPending('g1'), true);

  // Retry is skipped again: no second notice, and g1 gives up.
  calls.length = 0;
  await checks.retryFolder('path:/giveup', false, id => makeCtx(id, skippedOp));
  assert.deepEqual(calls, [['g1', 'run_turn_checks']]);
  assert.deepEqual(notices, [skippedOp.skipped]);
  assert.equal(checks.hasPending('g1'), false);

  // A subsequent folder-free signal does not retry g1 a second time.
  calls.length = 0;
  await checks.retryFolder('path:/giveup', false, id => makeCtx(id, failed));
  assert.deepEqual(calls, []);

  // Repair-once budget is preserved across skip -> retry: after a repair already ran,
  // a skipped repair-turn check that later retries and fails does NOT queue a second repair.
  const queued = [];
  const repairCtx = report => ({
    ...makeCtx('r1', report),
    onQueued: id => queued.push(id),
  });
  await checks.afterRun('r1', repairCtx(failed));
  assert.deepEqual(queued, ['r1']);
  // Repair turn starts (noteRunStart keeps repair budget) and its check is skipped then retried with failure.
  checks.noteRunStart('r1');
  await checks.afterRun('r1', repairCtx(skippedBusy));
  assert.equal(checks.hasPending('r1'), true);
  calls.length = 0; queued.length = 0;
  await checks.retryFolder('path:/giveup', false, () => repairCtx(failed));
  assert.deepEqual(calls, [['r1', 'run_turn_checks']]);
  assert.deepEqual(queued, []);
  assert.equal(checks.hasPending('r1'), false);
});

test('a new run, manual send, stale transition or disabling checks cancels pending retries', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const queued = [];
  const makeCtx = (id, state = { running: false, queued: 0 }, report = skippedBusy) => ({
    call: async command => { calls.push([id, command]); return command === 'queue_add' ? { id: 'q' } : report; },
    task: { id },
    folder: 'path:/cancel',
    isTeam: false,
    isBot: false,
    isRunning: () => state.running,
    queued: () => state.queued,
    onQueued: sessionId => queued.push(sessionId),
    onSkipped: () => {},
    onError: error => { throw error; },
  });

  // Starting a new run cancels the pending check.
  await checks.afterRun('c1', makeCtx('c1'));
  assert.equal(checks.hasPending('c1'), true);
  checks.noteRunStart('c1');
  assert.equal(checks.hasPending('c1'), false);
  calls.length = 0;
  await checks.retryFolder('path:/cancel', false, id => makeCtx(id, undefined, failed));
  assert.deepEqual(calls, []);

  // A manual send cancels the pending check.
  await checks.afterRun('c2', makeCtx('c2'));
  assert.equal(checks.hasPending('c2'), true);
  checks.noteManualSend('c2');
  assert.equal(checks.hasPending('c2'), false);

  // Turning checks off clears pending entries.
  await checks.afterRun('c3', makeCtx('c3'));
  assert.equal(checks.hasPending('c3'), true);
  checks.setEnabled(false);
  assert.equal(checks.hasPending('c3'), false);
  checks.setEnabled(true);

  // A run starting mid-retry makes the late retry result stale and drops it.
  await checks.afterRun('c4', makeCtx('c4'));
  calls.length = 0;
  let releaseRetry;
  const retryPromise = checks.retryFolder('path:/cancel', false, () => ({
    ...makeCtx('c4'),
    call: async command => {
      calls.push(['c4', command]);
      await new Promise(resolve => { releaseRetry = resolve; });
      return failed;
    },
  }));
  // A second retryFolder while c4 is already retrying must not start a duplicate retry.
  await checks.retryFolder('path:/cancel', false, id => makeCtx(id, undefined, failed));
  assert.deepEqual(calls, [['c4', 'run_turn_checks']]);
  checks.noteRunStart('c4');
  releaseRetry();
  await retryPromise;
  assert.deepEqual(queued, []);
  assert.equal(checks.hasPending('c4'), false);
});
