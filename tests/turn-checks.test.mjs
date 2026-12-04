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
    call: async command => { calls.push(command); return command === 'queue_add' ? { id: 'entry' } : (id === 'broken' ? failed : passed); },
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

test('guards: off, teams, bots, remote tasks, webMode, running tasks and occupied queues never run checks', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const base = { call: async () => failed, task: { id: 't' }, isTeam: false, isBot: false, isRunning: false, queued: 0, onQueued: () => {}, onError: () => { throw new Error('unexpected'); } };
  const seen = [];
  await checks.afterRun('t', { ...base, call: async command => { if (command === 'run_turn_checks') seen.push('run'); return failed; } });
  assert.deepEqual(seen, ['run']);

  for (const broken of [
    { ...base, task: undefined },
    { ...base, task: { id: 't', remoteDevice: { id: 'mac-2' } } },
    { ...base, webMode: true },
    { ...base, isTeam: true },
    { ...base, isBot: true },
    { ...base, isRunning: true },
    { ...base, queued: 2 },
    // Archived, settled, queue-held and usage-limited tasks would not start a repair, so they take no check either.
    { ...base, archived: true },
    { ...base, completed: () => true },
    { ...base, queueHeld: true },
    { ...base, limited: () => true },
  ]) {
    seen.length = 0;
    await checks.afterRun('t', broken);
    assert.deepEqual(seen, [], JSON.stringify(broken));
  }

  // finishFolder also skips remote tasks and webMode contexts.
  seen.length = 0;
  await checks.finishFolder({
    sessionId: 'remote-1',
    folder: 'remote:mac-2:path:/repo',
    runOwn: true,
    folderBusy: false,
    contextFor: id => ({
      ...base,
      task: { id, remoteDevice: { id: 'mac-2' } },
      call: async command => { if (command === 'run_turn_checks') seen.push(id); return failed; },
    }),
  });
  assert.deepEqual(seen, []);

  memory.set('pandacode.turnChecks', 'false');
  seen.length = 0;
  await checks.afterRun('t', base);
  assert.deepEqual(seen, [], 'the toggle off skips everything');
});

test('a folder pass drops pending sessions that became limited, archived or queue-held and never repairs a held sibling', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const queued = [];
  const makeCtx = (id, folder, flags = {}, report = failed) => ({
    call: async (command, args) => {
      calls.push([id, command]);
      if (command === 'queue_add') { queued.push(args.sessionId); return { id: 'q' }; }
      return report;
    },
    task: { id },
    folder,
    isTeam: false,
    isBot: false,
    isRunning: false,
    queued: 0,
    onQueued: () => {},
    onSkipped: () => {},
    onError: error => { throw error; },
    ...flags,
  });
  // ok1 already spent its repair budget in an earlier folder window.
  await checks.afterRun('ok1', makeCtx('ok1', 'path:/budget'));
  assert.deepEqual(queued, ['ok1']);
  calls.length = 0;
  queued.length = 0;

  // Five sessions skipped in path:/flags; four of them cannot take a check or a repair any more.
  for (const id of ['lim', 'arch', 'held', 'ok1', 'ok2']) {
    await checks.afterRun(id, makeCtx(id, 'path:/flags', {}, skippedBusy));
    assert.equal(checks.hasPending(id), true);
  }
  calls.length = 0;
  // A clean run end in that folder (the ended task is a team) checks the first still-eligible session, ok1, and the
  // one repair goes to the next eligible sibling, ok2: the queue-held and other unavailable sessions get nothing.
  await checks.finishFolder({
    sessionId: 'team',
    folder: 'path:/flags',
    runOwn: true,
    folderBusy: false,
    contextFor: id => makeCtx(id, 'path:/flags', {
      isTeam: id === 'team',
      limited: id === 'lim',
      archived: id === 'arch',
      queueHeld: id === 'held',
    }),
  });
  assert.deepEqual(calls, [['ok1', 'run_turn_checks'], ['ok2', 'queue_add']]);
  assert.deepEqual(queued, ['ok2']);
  for (const id of ['lim', 'arch', 'held', 'ok1', 'ok2']) assert.equal(checks.hasPending(id), false, id);
});

test('a run starting in the folder mid-check discards the result: nothing repaired or cleared, the checked session stays pending', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const queued = [];
  /** `hold.id`'s next check waits for `release`, so a sibling run can start while it is in flight. */
  const hold = { id: '', release: undefined };
  const makeCtx = (id, report = failed, overrides = {}) => ({
    call: async (command, args) => {
      calls.push([id, command]);
      if (command === 'queue_add') { queued.push([args.sessionId, args.text]); return { id: 'q' }; }
      if (hold.id === id) {
        hold.id = '';
        await new Promise(resolve => { hold.release = resolve; });
      }
      return report;
    },
    task: { id },
    folder: 'path:/mid-check',
    isTeam: false,
    isBot: false,
    isRunning: false,
    queued: 0,
    onQueued: () => {},
    onSkipped: () => {},
    onError: error => { throw error; },
    ...overrides,
  });
  const turn = () => new Promise(resolve => setTimeout(resolve, 0));
  let siblingRunning = false;

  // x2 is already pending from an earlier skip; x1's own turn ends cleanly and its check starts.
  await checks.afterRun('x2', makeCtx('x2', skippedBusy));
  calls.length = 0;
  hold.id = 'x1';
  const window = checks.finishFolder({
    sessionId: 'x1',
    folder: 'path:/mid-check',
    runOwn: true,
    folderBusy: () => siblingRunning,
    contextFor: id => makeCtx(id),
  });
  await turn();
  assert.deepEqual(calls, [['x1', 'run_turn_checks']]);

  // A sibling run starts in the folder while x1's check is still running: the result is dropped, x1 joins x2 as
  // pending (x2 is not cleared), and no repair is queued against a tree that is changing again.
  siblingRunning = true;
  hold.release();
  await window;
  assert.deepEqual(calls, [['x1', 'run_turn_checks']]);
  assert.deepEqual(queued, []);
  assert.equal(checks.hasPending('x1'), true);
  assert.equal(checks.hasPending('x2'), true);
  checks.forgetSession('x2');

  // The sibling's run stops (runOwn: false): still nothing, and the folder now stays unchecked until a run there
  // ends cleanly. An idle signal's retryFolder neither checks the possibly half-edited tree nor repairs anything.
  await checks.finishFolder({
    sessionId: 'y1',
    folder: 'path:/mid-check',
    runOwn: false,
    folderBusy: () => siblingRunning,
    contextFor: id => makeCtx(id),
  });
  siblingRunning = false;
  await checks.retryFolder('path:/mid-check', () => siblingRunning, id => makeCtx(id));
  assert.deepEqual(calls, [['x1', 'run_turn_checks']]);
  assert.deepEqual(queued, []);
  assert.equal(checks.hasPending('x1'), true);

  // The next clean run end in that folder (here a team task, which takes no check of its own) checks x1 once and
  // queues its single repair, proving its repair budget was untouched by the discarded result.
  await checks.finishFolder({
    sessionId: 'y2',
    folder: 'path:/mid-check',
    runOwn: true,
    folderBusy: () => siblingRunning,
    contextFor: id => makeCtx(id, failed, { isTeam: id === 'y2' }),
  });
  assert.deepEqual(calls, [['x1', 'run_turn_checks'], ['x1', 'run_turn_checks'], ['x1', 'queue_add']]);
  assert.deepEqual(queued, [['x1', sharedRepair('npm test', '3 tests failed')]]);
  assert.equal(checks.hasPending('x1'), false);

  // The same discard during a retry keeps the retried session pending instead of giving up.
  calls.length = 0;
  queued.length = 0;
  await checks.afterRun('q1', makeCtx('q1', skippedBusy));
  calls.length = 0;
  hold.id = 'q1';
  const retryWindow = checks.retryFolder('path:/mid-check', () => siblingRunning, id => makeCtx(id));
  await turn();
  assert.deepEqual(calls, [['q1', 'run_turn_checks']]);
  siblingRunning = true;
  hold.release();
  await retryWindow;
  assert.deepEqual(calls, [['q1', 'run_turn_checks']]);
  assert.deepEqual(queued, []);
  assert.equal(checks.hasPending('q1'), true);
  siblingRunning = false;
  await checks.retryFolder('path:/mid-check', () => siblingRunning, id => makeCtx(id));
  assert.deepEqual(calls, [['q1', 'run_turn_checks'], ['q1', 'run_turn_checks'], ['q1', 'queue_add']]);
  assert.equal(checks.hasPending('q1'), false);
});

test('the repair prompt names the check, carries the native output tail, and switches to folder-neutral wording when shared', () => {
  const prompt = checks.repairPrompt(failed);
  assert.match(prompt, /Project checks failed after your last turn \(npm test\)/);
  assert.match(prompt, /```\n3 tests failed\n```/);
  assert.equal(checks.repairPrompt({ checked: true, name: 'cargo check', ok: false, output: '' }), 'Project checks failed after your last turn (cargo check). Fix the failures before anything else; do not start new work.');
  assert.equal(checks.repairPrompt(noPlan), 'Project checks failed after your last turn (project checks). Fix the failures before anything else; do not start new work.');

  const sharedPrompt = checks.repairPrompt(failed, { shared: true });
  assert.equal(
    sharedPrompt,
    "Project checks are failing in this folder (npm test). The failures may come from another session's edits in this folder. Fix the failures before anything else; do not start new work.\n\n```\n3 tests failed\n```",
  );
  assert.doesNotMatch(sharedPrompt, /after your last turn/);
  assert.match(sharedPrompt, /```\n3 tests failed\n```/);
  assert.equal(
    checks.repairPrompt({ checked: true, name: 'cargo check', ok: false, output: '' }, { shared: true }),
    "Project checks are failing in this folder (cargo check). The failures may come from another session's edits in this folder. Fix the failures before anything else; do not start new work.",
  );

  // Only the checker's own two prompt leads count as a repair; a user's message about checks does not.
  assert.equal(checks.isRepairPrompt(prompt), true);
  assert.equal(checks.isRepairPrompt(sharedPrompt), true);
  assert.equal(checks.isRepairPrompt('Project checks are failing in this folder (npm test). Fix the failures before anything else; do not start new work.'), true);
  assert.equal(checks.isRepairPrompt('Please run the project checks again.'), false);
  assert.equal(checks.isRepairPrompt('Project checks failed after your last turn too, fix them.'), false);
  assert.equal(checks.isRepairPrompt(''), false);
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
const skippedExit = { checked: false, reason: 'A previous run in this folder is still shutting down. Try again.', skipped: 'A previous run in this folder is still shutting down. Try again.' };
/** The repair text a sibling receives (not the session whose turn was just checked). */
const sharedRepair = (name, output) =>
  `Project checks are failing in this folder (${name}). The failures may come from another session's edits in this folder. Fix the failures before anything else; do not start new work.\n\n\`\`\`\n${output}\n\`\`\``;

test('skipNotice formats auto-retry wording and strips trailing Try again', () => {
  assert.equal(
    checks.skipNotice(skippedExit.skipped),
    'Project checks will run when the folder is free. A previous run in this folder is still shutting down.',
  );
  assert.equal(
    checks.skipNotice(skippedOp.skipped),
    'Project checks will run when the folder is free. Wait for the active operation in this folder to finish first.',
  );
  assert.equal(
    checks.skipNotice('Try again.'),
    'Project checks will run when the folder is free.',
  );
});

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

test('5 pending sessions + 1 ended task run exactly one check and queue at most one repair per folder', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const notices = [];
  const calls = [];
  const queued = [];
  const texts = [];
  const makeCtx = (id, folder, report = failed, overrides = {}) => ({
    call: async (command, args) => {
      calls.push([id, command]);
      if (command === 'queue_add') {
        texts.push([id, args.text]);
        return { id: 'q' };
      }
      return report;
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
    ...overrides,
  });

  // 5 tasks in path:/repo skip while another task holds it: only the first notifies.
  const pendingIds = ['s1', 's2', 's3', 's4', 's5'];
  for (const id of pendingIds) {
    await checks.afterRun(id, makeCtx(id, 'path:/repo', skippedBusy));
    assert.equal(checks.hasPending(id), true);
  }
  assert.deepEqual(notices, [['s1', skippedBusy.skipped]]);

  // A different folder still gets its own single notice.
  await checks.afterRun('other', makeCtx('other', 'path:/other', skippedBusy));
  assert.deepEqual(notices, [['s1', skippedBusy.skipped], ['other', skippedBusy.skipped]]);

  // While another task still runs in path:/repo, retryFolder waits without burning retries.
  calls.length = 0;
  await checks.retryFolder('path:/repo', true, id => makeCtx(id, 'path:/repo', failed));
  assert.deepEqual(calls, []);
  for (const id of pendingIds) assert.equal(checks.hasPending(id), true);

  // When the ended task has its own check due, run only that one check, clear all 5 pending,
  // and queue at most one repair (to the ended task, with "after your last turn").
  await checks.finishFolder({
    sessionId: 'ended',
    folder: 'path:/repo',
    runOwn: true,
    folderBusy: false,
    contextFor: id => makeCtx(id, 'path:/repo', failed),
  });
  assert.deepEqual(calls, [['ended', 'run_turn_checks'], ['ended', 'queue_add']]);
  assert.deepEqual(queued, ['ended']);
  assert.match(texts[0][1], /after your last turn/);
  for (const id of pendingIds) assert.equal(checks.hasPending(id), false);
  assert.equal(checks.hasPending('ended'), false);
  assert.equal(checks.hasPending('other'), true);

  // A stopped or failed run (runOwn: false) never retries the folder against a possibly half-edited tree:
  // nothing runs, nothing is repaired, and all 5 sessions stay pending for the next clean finish or the timer.
  const pendingIds2 = ['p1', 'p2', 'p3', 'p4', 'p5'];
  for (const id of pendingIds2) {
    await checks.afterRun(id, makeCtx(id, 'path:/repo2', skippedBusy));
    assert.equal(checks.hasPending(id), true);
  }
  calls.length = 0;
  queued.length = 0;
  texts.length = 0;
  await checks.finishFolder({
    sessionId: 'stopped',
    folder: 'path:/repo2',
    runOwn: false,
    folderBusy: false,
    contextFor: id => makeCtx(id, 'path:/repo2', failed),
  });
  assert.deepEqual(calls, []);
  assert.deepEqual(queued, []);
  for (const id of pendingIds2) assert.equal(checks.hasPending(id), true);

  // When a run in that folder ends cleanly but has no check due (here a team task), the 5 pending sessions run
  // only the first eligible pending session once, clear all 5, and queue at most one folder-neutral repair (to p1).
  await checks.finishFolder({
    sessionId: 'stopped',
    folder: 'path:/repo2',
    runOwn: true,
    folderBusy: false,
    contextFor: id => makeCtx(id, 'path:/repo2', failed, { isTeam: id === 'stopped' }),
  });
  assert.deepEqual(calls, [['p1', 'run_turn_checks'], ['p1', 'queue_add']]);
  assert.deepEqual(queued, ['p1']);
  assert.match(texts[0][1], /Project checks are failing in this folder \(npm test\)/);
  for (const id of pendingIds2) assert.equal(checks.hasPending(id), false);

  // If the first pending session became ineligible (e.g. plan mode), the next eligible pending runs once.
  for (const id of ['m1', 'm2', 'm3']) {
    await checks.afterRun(id, makeCtx(id, 'path:/repo3', skippedBusy));
  }
  calls.length = 0;
  queued.length = 0;
  texts.length = 0;
  await checks.finishFolder({
    sessionId: 'team-task',
    folder: 'path:/repo3',
    runOwn: true,
    folderBusy: false,
    contextFor: id => ({
      ...makeCtx(id, 'path:/repo3', failed),
      isTeam: id === 'team-task',
      mode: id === 'm1' ? 'plan' : 'auto',
    }),
  });
  assert.deepEqual(calls, [['m2', 'run_turn_checks'], ['m2', 'queue_add']]);
  assert.deepEqual(queued, ['m2']);
  assert.match(texts[0][1], /Project checks are failing in this folder \(npm test\)/);
  for (const id of ['m1', 'm2', 'm3']) assert.equal(checks.hasPending(id), false);

  // Clean up other folder state.
  checks.forgetSession('other');
  assert.equal(checks.hasPending('other'), false);
});

test('turns finishing while a check is in flight are recorded as pending and run one deferred follow-up pass without overlap', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const queued = [];
  let releaseFirst;
  const makeCtx = (id, folder, { hold = false, report = failed } = {}) => ({
    call: async command => {
      calls.push([id, command]);
      if (command === 'queue_add') return { id: 'q' };
      if (hold) await new Promise(resolve => { releaseFirst = resolve; });
      return report;
    },
    task: { id, projectId: folder },
    folder,
    isTeam: false,
    isBot: false,
    isRunning: false,
    queued: 0,
    onQueued: sessionId => queued.push(sessionId),
    onSkipped: () => {},
    onError: error => { throw error; },
  });

  await checks.afterRun('w1', {
    ...makeCtx('w1', 'path:/overlap'),
    call: async () => skippedBusy,
  });
  calls.length = 0;

  const firstWindow = checks.finishFolder({
    sessionId: 'w2',
    folder: 'path:/overlap',
    runOwn: true,
    folderBusy: false,
    contextFor: id => makeCtx(id, 'path:/overlap', {
      hold: id === 'w2',
      report: id === 'w2' ? passed : failed,
    }),
  });

  // Two turns finishing while w2's check is in flight do not overlap w2; both are recorded as pending
  // so a single follow-up pass checks the folder once w2's window finishes.
  await checks.finishFolder({
    sessionId: 'w3',
    folder: 'path:/overlap',
    runOwn: true,
    folderBusy: false,
    contextFor: id => makeCtx(id, 'path:/overlap', { report: failed }),
  });
  await checks.finishFolder({
    sessionId: 'w3b',
    folder: 'path:/overlap',
    runOwn: true,
    folderBusy: false,
    contextFor: id => makeCtx(id, 'path:/overlap', { report: failed }),
  });
  await checks.retryFolder('path:/overlap', false, id => makeCtx(id, 'path:/overlap', { report: failed }));
  assert.deepEqual(calls, [['w2', 'run_turn_checks']]);
  assert.equal(checks.hasPending('w3'), true);
  assert.equal(checks.hasPending('w3b'), true);

  // Another folder is not blocked by path:/overlap.
  await checks.finishFolder({
    sessionId: 'other-run',
    folder: 'path:/separate',
    runOwn: true,
    folderBusy: false,
    contextFor: id => makeCtx(id, 'path:/separate', { report: failed }),
  });
  assert.deepEqual(calls, [
    ['w2', 'run_turn_checks'],
    ['other-run', 'run_turn_checks'],
    ['other-run', 'queue_add'],
  ]);

  // Releasing w2 discards its result (w3 and w3b ended in the folder during the check), then runs ONE follow-up
  // pass for the first pending session (w1) that covers w1, w2, w3 and w3b: one check, one repair, all four cleared.
  releaseFirst();
  await firstWindow;
  assert.deepEqual(calls, [
    ['w2', 'run_turn_checks'],
    ['other-run', 'run_turn_checks'],
    ['other-run', 'queue_add'],
    ['w1', 'run_turn_checks'],
    ['w1', 'queue_add'],
  ]);
  assert.deepEqual(queued, ['other-run', 'w1']);
  for (const id of ['w1', 'w2', 'w3', 'w3b']) assert.equal(checks.hasPending(id), false, id);

  // Direct afterRun calls while a check is in flight also defer instead of dropping: a2's clean end during a1's
  // failing check discards a1's result (no repair from it), and the one follow-up pass checks the deferred a2
  // and shares its result (and single repair) with a1.
  calls.length = 0;
  queued.length = 0;
  let releaseAfter;
  const inFlightAfter = checks.afterRun('a1', {
    ...makeCtx('a1', 'path:/after-overlap'),
    call: async command => {
      calls.push(['a1', command]);
      if (command === 'run_turn_checks') await new Promise(resolve => { releaseAfter = resolve; });
      return command === 'queue_add' ? { id: 'q' } : failed;
    },
  });
  await checks.afterRun('a2', makeCtx('a2', 'path:/after-overlap', { report: failed }));
  assert.deepEqual(calls, [['a1', 'run_turn_checks']]);
  assert.equal(checks.hasPending('a2'), true);
  releaseAfter();
  await inFlightAfter;
  assert.deepEqual(calls, [
    ['a1', 'run_turn_checks'],
    ['a2', 'run_turn_checks'],
    ['a2', 'queue_add'],
  ]);
  assert.deepEqual(queued, ['a2']);
  assert.equal(checks.hasPending('a1'), false);
  assert.equal(checks.hasPending('a2'), false);
});

test('repair recipient picks the first eligible, non-stale, unrepaired session in [checked, ...pending siblings] with folder-neutral wording', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const queued = [];
  const makeCtx = (id, folder, report = failed, overrides = {}) => ({
    call: async (command, args) => {
      calls.push([id, command]);
      if (command === 'queue_add') {
        queued.push({ id: args.sessionId, text: args.text });
        return { id: 'q' };
      }
      return report;
    },
    task: { id, projectId: folder },
    folder,
    isTeam: false,
    isBot: false,
    isRunning: false,
    queued: 0,
    onQueued: () => {},
    onSkipped: () => {},
    onError: error => { throw error; },
    ...overrides,
  });

  // Exhaust repair budgets for 'checked-used' and 'sib-repaired' first (in isolated folders).
  await checks.afterRun('checked-used', makeCtx('checked-used', 'path:/init-1', failed));
  await checks.afterRun('sib-repaired', makeCtx('sib-repaired', 'path:/init-2', failed));
  assert.equal(queued.length, 2);
  calls.length = 0;
  queued.length = 0;

  // Put siblings into pending in path:/recipient:
  // sib-repaired (already repaired), sib-stale (will get noteManualSend mid-check), sib-plan (plan mode),
  // sib-good-1 (eligible & unrepaired), sib-good-2 (also eligible & unrepaired, must not get a 2nd repair).
  for (const id of ['sib-repaired', 'sib-stale', 'sib-plan', 'sib-good-1', 'sib-good-2']) {
    await checks.afterRun(id, makeCtx(id, 'path:/recipient', skippedBusy));
    assert.equal(checks.hasPending(id), true);
  }
  calls.length = 0;

  // 'checked-used' starts its repair turn and finishes cleanly, running the shared check for path:/recipient.
  // (A sibling run starting mid-check would instead discard the result, which the mid-check tests cover.)
  checks.noteRunStart('checked-used');
  await checks.finishFolder({
    sessionId: 'checked-used',
    folder: 'path:/recipient',
    runOwn: true,
    folderBusy: false,
    contextFor: id => makeCtx(id, 'path:/recipient', failed, {
      mode: id === 'sib-plan' ? 'plan' : 'auto',
      call: async (command, args) => {
        calls.push([id, command]);
        if (command === 'run_turn_checks') {
          checks.noteManualSend('sib-stale');
          return failed;
        }
        queued.push({ id: args.sessionId, text: args.text });
        return { id: 'q' };
      },
    }),
  });

  // Only one check ran (on checked-used), and only ONE repair was queued — to sib-good-1, with folder-neutral wording.
  assert.deepEqual(calls, [['checked-used', 'run_turn_checks'], ['sib-good-1', 'queue_add']]);
  assert.equal(queued.length, 1);
  assert.equal(queued[0].id, 'sib-good-1');
  assert.match(queued[0].text, /^Project checks are failing in this folder \(npm test\)\./);
  assert.doesNotMatch(queued[0].text, /after your last turn/);
  for (const id of ['sib-repaired', 'sib-stale', 'sib-plan', 'sib-good-1', 'sib-good-2']) {
    assert.equal(checks.hasPending(id), false);
  }
});

test('stale or errored mid-check clears only the chosen session, resets siblings, and runs a follow-up pass when idle', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const queued = [];
  const errors = [];
  const makeCtx = (id, folder, report = failed, overrides = {}) => ({
    call: async command => {
      calls.push([id, command]);
      if (command === 'queue_add') return { id: 'q' };
      return report;
    },
    task: { id, projectId: folder },
    folder,
    isTeam: false,
    isBot: false,
    isRunning: false,
    queued: 0,
    onQueued: sessionId => queued.push(sessionId),
    onSkipped: () => {},
    onError: error => errors.push([id, error.message]),
    ...overrides,
  });

  // 1) IPC error mid-check on e1: clears only e1, keeps e2, and immediately checks e2 since the folder is idle.
  await checks.afterRun('e1', makeCtx('e1', 'path:/err', skippedBusy));
  await checks.afterRun('e2', makeCtx('e2', 'path:/err', skippedBusy));
  calls.length = 0;
  await checks.retryFolder('path:/err', false, id => ({
    ...makeCtx(id, 'path:/err', failed),
    call: async command => {
      calls.push([id, command]);
      if (command === 'run_turn_checks' && id === 'e1') throw new Error('IPC disconnected');
      if (command === 'queue_add') return { id: 'q' };
      return failed;
    },
  }));
  assert.deepEqual(errors, [['e1', 'IPC disconnected']]);
  assert.deepEqual(calls, [['e1', 'run_turn_checks'], ['e2', 'run_turn_checks'], ['e2', 'queue_add']]);
  assert.deepEqual(queued, ['e2']);
  assert.equal(checks.hasPending('e1'), false);
  assert.equal(checks.hasPending('e2'), false);

  // 2) Chosen session goes stale while folder stays idle (e.g. switched to plan mode): sibling runs immediately.
  calls.length = 0;
  queued.length = 0;
  await checks.afterRun('st1', makeCtx('st1', 'path:/stale-idle', skippedBusy));
  await checks.afterRun('st2', makeCtx('st2', 'path:/stale-idle', skippedBusy));
  calls.length = 0;
  let st1Mode = 'auto';
  await checks.retryFolder('path:/stale-idle', false, id => ({
    ...makeCtx(id, 'path:/stale-idle', failed),
    mode: () => (id === 'st1' ? st1Mode : 'auto'),
    call: async command => {
      calls.push([id, command]);
      if (command === 'run_turn_checks' && id === 'st1') {
        st1Mode = 'plan';
        return failed;
      }
      if (command === 'queue_add') return { id: 'q' };
      return failed;
    },
  }));
  assert.deepEqual(calls, [['st1', 'run_turn_checks'], ['st2', 'run_turn_checks'], ['st2', 'queue_add']]);
  assert.deepEqual(queued, ['st2']);
  assert.equal(checks.hasPending('st1'), false);
  assert.equal(checks.hasPending('st2'), false);

  // 3) Chosen session goes stale because it started running (folder now busy):
  // clears only sb1, keeps sb2 pending (retrying reset to false) without running while busy, then runs sb2 once idle.
  calls.length = 0;
  queued.length = 0;
  await checks.afterRun('sb1', makeCtx('sb1', 'path:/stale-busy', skippedBusy));
  await checks.afterRun('sb2', makeCtx('sb2', 'path:/stale-busy', skippedBusy));
  calls.length = 0;
  let sb1Running = false;
  await checks.retryFolder('path:/stale-busy', () => sb1Running, id => ({
    ...makeCtx(id, 'path:/stale-busy', failed),
    isRunning: () => (id === 'sb1' ? sb1Running : false),
    call: async command => {
      calls.push([id, command]);
      if (command === 'run_turn_checks' && id === 'sb1') {
        sb1Running = true;
        checks.noteRunStart('sb1');
        return failed;
      }
      if (command === 'queue_add') return { id: 'q' };
      return failed;
    },
  }));
  assert.deepEqual(calls, [['sb1', 'run_turn_checks']]);
  assert.equal(checks.hasPending('sb1'), false);
  assert.equal(checks.hasPending('sb2'), true);

  // Once sb1 finishes with an error (runOwn: false), nothing runs against its possibly half-edited tree: neither
  // that finish nor an idle signal's retryFolder checks sb2, which stays pending with its retrying flag reset.
  sb1Running = false;
  await checks.finishFolder({
    sessionId: 'sb1',
    folder: 'path:/stale-busy',
    runOwn: false,
    folderBusy: false,
    contextFor: id => makeCtx(id, 'path:/stale-busy', failed),
  });
  assert.deepEqual(calls, [['sb1', 'run_turn_checks']]);
  assert.equal(checks.hasPending('sb2'), true);
  await checks.retryFolder('path:/stale-busy', false, id => makeCtx(id, 'path:/stale-busy', failed));
  assert.deepEqual(calls, [['sb1', 'run_turn_checks']]);
  // The next clean run end in the folder (a team task, so no check of its own) runs sb2 once cleanly.
  await checks.finishFolder({
    sessionId: 'sb-clean',
    folder: 'path:/stale-busy',
    runOwn: true,
    folderBusy: false,
    contextFor: id => makeCtx(id, 'path:/stale-busy', failed, { isTeam: id === 'sb-clean' }),
  });
  assert.deepEqual(calls, [['sb1', 'run_turn_checks'], ['sb2', 'run_turn_checks'], ['sb2', 'queue_add']]);
  assert.deepEqual(queued, ['sb2']);
  assert.equal(checks.hasPending('sb2'), false);
});

test('retry gives up after one skipped retry across all pending sessions without a second notice, and honours repair-once', async () => {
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
  await checks.afterRun('g2', makeCtx('g2', skippedOp));
  assert.deepEqual(notices, [skippedOp.skipped]);
  assert.equal(checks.hasPending('g1'), true);
  assert.equal(checks.hasPending('g2'), true);

  // Retry runs once (g1), is skipped again: no second notice, and both g1 and g2 give up.
  calls.length = 0;
  await checks.retryFolder('path:/giveup', false, id => makeCtx(id, skippedOp));
  assert.deepEqual(calls, [['g1', 'run_turn_checks']]);
  assert.deepEqual(notices, [skippedOp.skipped]);
  assert.equal(checks.hasPending('g1'), false);
  assert.equal(checks.hasPending('g2'), false);

  // A subsequent folder-free signal does not retry either session.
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

test('bounded ~20 s timer retries non-agent blockers while idle, up to 3 timed attempts, then gives up with one notice per folder', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const flush = async () => {
    for (let i = 0; i < 6; i++) await Promise.resolve();
  };

  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const notices = [];
  const givenUp = [];
  const queued = [];
  let reportForT1 = skippedOp;
  let folderBusy = true;

  const makeTimerCtx = (id, folder, getReport) => ({
    call: async (command, args) => {
      calls.push([id, command]);
      if (command === 'queue_add') {
        queued.push({ id: args.sessionId, text: args.text });
        return { id: 'q' };
      }
      return getReport();
    },
    task: { id, projectId: folder },
    folder,
    isTeam: false,
    isBot: false,
    isRunning: false,
    queued: 0,
    onQueued: () => {},
    onSkipped: reason => notices.push(reason),
    onGivenUp: notice => givenUp.push([id, notice]),
    onError: error => { throw error; },
  });

  // 1) A clean finish while an agent run is active in the folder: the ended task is remembered pending with the
  // agent-run notice, without a check call that could only be skipped. Ticking 4 x 20 s neither calls
  // run_turn_checks nor burns attempts while the run is active.
  await checks.finishFolder({
    sessionId: 't1',
    folder: 'path:/timed-recover',
    runOwn: true,
    folderBusy: () => folderBusy,
    contextFor: id => makeTimerCtx(id, 'path:/timed-recover', () => reportForT1),
  });
  assert.equal(checks.hasPending('t1'), true);
  assert.deepEqual(notices, [checks.AGENT_RUN_SKIP]);
  assert.deepEqual(calls, []);
  calls.length = 0;

  for (let i = 0; i < 4; i++) {
    t.mock.timers.tick(checks.TIMED_RETRY_MS);
    await flush();
  }
  assert.deepEqual(calls, []);
  assert.equal(checks.hasPending('t1'), true);

  // Once no run is active, attempt 1 at +20 s is still skipped by the operation -> stays pending, no second notice.
  folderBusy = false;
  t.mock.timers.tick(checks.TIMED_RETRY_MS);
  await flush();
  assert.deepEqual(calls, [['t1', 'run_turn_checks']]);
  assert.deepEqual(notices, [checks.AGENT_RUN_SKIP]);
  assert.equal(checks.hasPending('t1'), true);

  // Attempt 2 at +40 s finds the folder free -> runs the check, queues one folder-neutral repair, and cancels the timer.
  reportForT1 = failed;
  t.mock.timers.tick(checks.TIMED_RETRY_MS);
  await flush();
  assert.deepEqual(calls, [['t1', 'run_turn_checks'], ['t1', 'run_turn_checks'], ['t1', 'queue_add']]);
  assert.equal(queued.length, 1);
  assert.match(queued[0].text, /^Project checks are failing in this folder \(npm test\)\./);
  assert.equal(checks.hasPending('t1'), false);

  calls.length = 0;
  t.mock.timers.tick(checks.TIMED_RETRY_MS * 3);
  await flush();
  assert.deepEqual(calls, []);

  // 2) Persistent blocker (e.g. long console / shutting-down run): 3 timed attempts (~20 s, ~40 s, ~60 s), then
  // one neutral give-up notice for the folder (not per pending session) and no further calls.
  notices.length = 0;
  await checks.afterRun('t2', makeTimerCtx('t2', 'path:/timed-cap', () => skippedExit));
  await checks.afterRun('t3', makeTimerCtx('t3', 'path:/timed-cap', () => skippedExit));
  assert.deepEqual(notices, [skippedExit.skipped]);
  calls.length = 0;
  assert.deepEqual(givenUp, []);

  for (let attempt = 1; attempt <= checks.MAX_TIMED_RETRIES; attempt++) {
    t.mock.timers.tick(checks.TIMED_RETRY_MS);
    await flush();
    assert.equal(calls.length, attempt);
    assert.equal(checks.hasPending('t2'), attempt < checks.MAX_TIMED_RETRIES);
    assert.equal(checks.hasPending('t3'), attempt < checks.MAX_TIMED_RETRIES);
  }
  assert.deepEqual(notices, [skippedExit.skipped]);
  assert.deepEqual(givenUp, [['t2', checks.GIVE_UP_NOTICE]]);
  assert.equal(checks.GIVE_UP_NOTICE, 'Project checks were skipped: the folder stayed busy.');

  // Further ticks make no calls and emit no notices.
  calls.length = 0;
  t.mock.timers.tick(checks.TIMED_RETRY_MS * 3);
  await flush();
  assert.deepEqual(calls, []);
  assert.deepEqual(givenUp, [['t2', checks.GIVE_UP_NOTICE]]);

  // 3) When the last timed attempt's chosen session goes stale mid-check (it started running), its result is
  // dropped and the remaining sibling is given up with the same single notice; nothing is repaired.
  calls.length = 0;
  givenUp.length = 0;
  let t4Running = false, t4Report = skippedOp;
  const staleCtx = id => ({
    ...makeTimerCtx(id, 'path:/timed-stale', () => (id === 't4' ? t4Report : skippedOp)),
    isRunning: () => (id === 't4' ? t4Running : false),
    call: async (command, args) => {
      calls.push([id, command]);
      if (command === 'queue_add') { queued.push(args.sessionId); return { id: 'q' }; }
      if (command === 'run_turn_checks' && id === 't4' && t4Report === failed) t4Running = true;
      return id === 't4' ? t4Report : skippedOp;
    },
  });
  await checks.afterRun('t4', staleCtx('t4'));
  await checks.afterRun('t5', staleCtx('t5'));
  calls.length = 0;
  const runCalls = () => calls.filter(([, command]) => command === 'run_turn_checks').map(([id]) => id);
  // Attempts 1 and 2 are skipped by the operation: both stay pending, no give-up yet.
  for (let attempt = 1; attempt < checks.MAX_TIMED_RETRIES; attempt++) {
    t.mock.timers.tick(checks.TIMED_RETRY_MS);
    await flush();
  }
  assert.deepEqual(runCalls(), ['t4', 't4']);
  assert.equal(checks.hasPending('t4'), true);
  assert.equal(checks.hasPending('t5'), true);
  assert.deepEqual(givenUp, []);
  // Attempt 3: t4 starts running mid-check, so its late result is dropped and t5 gives up with one notice.
  t4Report = failed;
  t.mock.timers.tick(checks.TIMED_RETRY_MS);
  await flush();
  assert.deepEqual(runCalls(), ['t4', 't4', 't4']);
  assert.deepEqual(calls.filter(([, command]) => command === 'queue_add'), []);
  assert.equal(checks.hasPending('t4'), false);
  assert.equal(checks.hasPending('t5'), false);
  assert.deepEqual(givenUp, [['t5', checks.GIVE_UP_NOTICE]]);
  t4Running = false;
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

/** A context whose `call` records `[id, command]` and returns `report` (or `{ id: 'q' }` for queue_add). */
function recordingContext(calls, queued, id, folder, report = failed, overrides = {}) {
  return {
    call: async (command, args) => {
      calls.push([id, command]);
      if (command === 'queue_add') { queued.push(args.sessionId); return { id: 'q' }; }
      return report;
    },
    task: { id, projectId: folder },
    folder,
    isTeam: false,
    isBot: false,
    isRunning: false,
    queued: 0,
    onQueued: () => {},
    onSkipped: () => {},
    onError: error => { throw error; },
    ...overrides,
  };
}

test('a stopped or failed done event checks nothing: pending siblings wait for the next clean run end there', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  // The host outcome decides when this window never saw the stop (Connect, the overlay, the tray, another window);
  // a local stop, failure or limit always wins.
  assert.equal(checks.endedCleanly(undefined, undefined), true);
  assert.equal(checks.endedCleanly(undefined, 'successful'), true);
  assert.equal(checks.endedCleanly(undefined, 'stopped'), false);
  assert.equal(checks.endedCleanly(undefined, 'failed'), false);
  assert.equal(checks.endedCleanly('stopped', undefined), false);
  assert.equal(checks.endedCleanly('failed', 'successful'), false);
  assert.equal(checks.endedCleanly('limited', undefined), false);

  const calls = [];
  const queued = [];
  const notices = [];
  const folder = 'path:/outcome';
  for (const [label, ending, outcome] of [['stopped from Connect', undefined, 'stopped'], ['failed', 'failed', 'failed']]) {
    // A sibling skipped earlier is pending in the folder, with its notice already shown.
    notices.length = 0;
    await checks.afterRun('p1', recordingContext(calls, queued, 'p1', folder, skippedBusy, { onSkipped: reason => notices.push(reason) }));
    assert.equal(checks.hasPending('p1'), true);
    assert.deepEqual(notices, [skippedBusy.skipped]);
    calls.length = 0;
    // The stopped or failed run ends in the same folder: no check runs, nothing is repaired, no notice appears, and
    // the pending sibling stays pending.
    await checks.finishFolder({
      sessionId: 'ended',
      folder,
      runOwn: checks.endedCleanly(ending, outcome),
      folderBusy: false,
      contextFor: id => recordingContext(calls, queued, id, folder),
    });
    assert.deepEqual(calls, [], label);
    assert.deepEqual(queued, [], label);
    assert.deepEqual(notices, [skippedBusy.skipped], label);
    assert.equal(checks.hasPending('p1'), true, label);
    checks.forgetSession('p1');
  }

  // A clean end under the same conditions runs the ended task's own check.
  calls.length = 0;
  await checks.finishFolder({
    sessionId: 'clean',
    folder,
    runOwn: checks.endedCleanly(undefined, 'successful'),
    folderBusy: false,
    contextFor: id => recordingContext(calls, queued, id, folder),
  });
  assert.deepEqual(calls, [['clean', 'run_turn_checks'], ['clean', 'queue_add']]);
  assert.deepEqual(queued, ['clean']);
});

test('a stopped run ending while a check is in flight defers no follow-up pass and arms no timed retry', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const flush = async () => {
    for (let i = 0; i < 6; i++) await Promise.resolve();
  };
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const queued = [];
  const folder = 'path:/inflight-stop';
  let release;
  await checks.afterRun('if-x2', recordingContext(calls, queued, 'if-x2', folder, skippedBusy));
  assert.equal(checks.hasPending('if-x2'), true);
  calls.length = 0;
  // if-x1's own clean finish starts its check, which stays in flight.
  const window = checks.finishFolder({
    sessionId: 'if-x1',
    folder,
    runOwn: true,
    folderBusy: false,
    contextFor: id => ({
      ...recordingContext(calls, queued, id, folder),
      call: async command => {
        calls.push(['if-x1', command]);
        await new Promise(resolve => { release = resolve; });
        return failed;
      },
    }),
  });
  await flush();
  assert.deepEqual(calls, [['if-x1', 'run_turn_checks']]);

  // A sibling run stops while that check is in flight: its finish defers no follow-up to after the check.
  await checks.finishFolder({
    sessionId: 'if-y1',
    folder,
    runOwn: false,
    folderBusy: false,
    contextFor: id => recordingContext(calls, queued, id, folder),
  });
  release();
  await window;
  // The check's result is discarded (a run ended in the folder during it): nothing is repaired, both sessions stay
  // pending, and no follow-up pass runs.
  assert.deepEqual(calls, [['if-x1', 'run_turn_checks']]);
  assert.deepEqual(queued, []);
  assert.equal(checks.hasPending('if-x1'), true);
  assert.equal(checks.hasPending('if-x2'), true);

  // The folder's tree may be half edited, so no timed retry fires for it either.
  for (let i = 0; i < 4; i++) {
    t.mock.timers.tick(checks.TIMED_RETRY_MS);
    await flush();
  }
  assert.deepEqual(calls, [['if-x1', 'run_turn_checks']]);
  assert.equal(checks.hasPending('if-x1'), true);
  assert.equal(checks.hasPending('if-x2'), true);

  // The next clean run end there (a team task, so no check of its own) runs one check and shares it.
  await checks.finishFolder({
    sessionId: 'if-y2',
    folder,
    runOwn: true,
    folderBusy: false,
    contextFor: id => recordingContext(calls, queued, id, folder, failed, { isTeam: id === 'if-y2' }),
  });
  assert.deepEqual(calls, [['if-x1', 'run_turn_checks'], ['if-x2', 'run_turn_checks'], ['if-x2', 'queue_add']]);
  assert.deepEqual(queued, ['if-x2']);
  assert.equal(checks.hasPending('if-x1'), false);
  assert.equal(checks.hasPending('if-x2'), false);
});

test('no timed retry is armed after a stopped run: an idle signal retries nothing until a clean run end', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const flush = async () => {
    for (let i = 0; i < 6; i++) await Promise.resolve();
  };
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const queued = [];
  const folder = 'path:/stopped';
  // Two sessions skipped while an operation held the folder: both pending, with the timed retry armed.
  await checks.afterRun('s1', recordingContext(calls, queued, 's1', folder, skippedOp));
  await checks.afterRun('s2', recordingContext(calls, queued, 's2', folder, skippedOp));
  assert.equal(checks.hasPending('s1'), true);
  assert.equal(checks.hasPending('s2'), true);
  calls.length = 0;

  // A run in that folder stops: its finish clears the timed retry instead of leaving it armed, so 80 s of ticks
  // run nothing against the possibly half-edited tree.
  await checks.finishFolder({
    sessionId: 'stopped',
    folder,
    runOwn: false,
    folderBusy: false,
    contextFor: id => recordingContext(calls, queued, id, folder),
  });
  for (let i = 0; i < 4; i++) {
    t.mock.timers.tick(checks.TIMED_RETRY_MS);
    await flush();
  }
  assert.deepEqual(calls, []);
  assert.deepEqual(queued, []);
  assert.equal(checks.hasPending('s1'), true);
  assert.equal(checks.hasPending('s2'), true);

  // An idle signal (retryFolder) retries nothing either, even with the folder reported free.
  await checks.retryFolder(folder, false, id => recordingContext(calls, queued, id, folder));
  assert.deepEqual(calls, []);

  // A failed run in the folder keeps it that way.
  await checks.finishFolder({
    sessionId: 'failed',
    folder,
    runOwn: false,
    folderBusy: false,
    contextFor: id => recordingContext(calls, queued, id, folder),
  });
  t.mock.timers.tick(checks.TIMED_RETRY_MS);
  await flush();
  assert.deepEqual(calls, []);

  // The next clean run end there (a team task, so no check of its own) checks the first pending session once,
  // shares the result with the other and queues one repair.
  await checks.finishFolder({
    sessionId: 'clean',
    folder,
    runOwn: true,
    folderBusy: false,
    contextFor: id => recordingContext(calls, queued, id, folder, failed, { isTeam: id === 'clean' }),
  });
  assert.deepEqual(calls, [['s1', 'run_turn_checks'], ['s1', 'queue_add']]);
  assert.deepEqual(queued, ['s1']);
  assert.equal(checks.hasPending('s1'), false);
  assert.equal(checks.hasPending('s2'), false);
});

test('a sibling run that starts and ends during the check discards its result even though the folder is idle again', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const queued = [];
  const folder = 'path:/start-end';
  let release;
  // se1's own clean finish starts its failing check, which stays in flight; the folder-busy flag never flips.
  const window = checks.finishFolder({
    sessionId: 'se1',
    folder,
    runOwn: true,
    folderBusy: () => false,
    contextFor: id => ({
      ...recordingContext(calls, queued, id, folder),
      call: async command => {
        calls.push(['se1', command]);
        if (command === 'run_turn_checks') await new Promise(resolve => { release = resolve; });
        return failed;
      },
    }),
  });
  await new Promise(resolve => setTimeout(resolve, 0));
  assert.deepEqual(calls, [['se1', 'run_turn_checks']]);

  // A sibling run starts and ends cleanly in the folder during the check (a team task, so it defers no check of
  // its own). The tree changed under the running check, so se1's late failure is neither shared nor repaired.
  checks.noteRunStart('se-y1', folder);
  await checks.finishFolder({
    sessionId: 'se-y1',
    folder,
    runOwn: true,
    folderBusy: () => false,
    contextFor: id => recordingContext(calls, queued, id, folder, failed, { isTeam: id === 'se-y1' }),
  });
  release();
  await window;
  assert.deepEqual(calls, [['se1', 'run_turn_checks']]);
  assert.deepEqual(queued, []);
  assert.equal(checks.hasPending('se1'), true);

  // The next clean run end that takes no check of its own checks se1 once and queues its single repair.
  await checks.finishFolder({
    sessionId: 'se-y2',
    folder,
    runOwn: true,
    folderBusy: () => false,
    contextFor: id => recordingContext(calls, queued, id, folder, failed, { isTeam: id === 'se-y2' }),
  });
  assert.deepEqual(calls, [['se1', 'run_turn_checks'], ['se1', 'run_turn_checks'], ['se1', 'queue_add']]);
  assert.deepEqual(queued, ['se1']);
  assert.equal(checks.hasPending('se1'), false);

  // Without any run in the folder during the check, the same result is used at once.
  calls.length = 0;
  queued.length = 0;
  await checks.finishFolder({
    sessionId: 'z1',
    folder: 'path:/start-end-quiet',
    runOwn: true,
    folderBusy: () => false,
    contextFor: id => recordingContext(calls, queued, id, 'path:/start-end-quiet'),
  });
  assert.deepEqual(calls, [['z1', 'run_turn_checks'], ['z1', 'queue_add']]);
  assert.deepEqual(queued, ['z1']);
});

test('a clean finish that finds the folder busy records the session pending, with one notice and no check call', async () => {
  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const queued = [];
  const notices = [];
  const folder = 'path:/busy-entry';
  let busy = true;
  const contextFor = id => recordingContext(calls, queued, id, folder, failed, { onSkipped: reason => notices.push(reason) });
  // Another run holds the folder when the first task finishes cleanly: the check that could only be skipped is not
  // started; the task is remembered pending and told once.
  await checks.finishFolder({ sessionId: 'b1', folder, runOwn: true, folderBusy: () => busy, contextFor });
  assert.deepEqual(calls, []);
  assert.deepEqual(queued, []);
  assert.equal(checks.hasPending('b1'), true);
  assert.deepEqual(notices, [checks.AGENT_RUN_SKIP]);

  // A second task finishing in the same state adds no second notice, and a retry signal while busy runs nothing.
  await checks.finishFolder({ sessionId: 'b2', folder, runOwn: true, folderBusy: () => busy, contextFor });
  assert.deepEqual(calls, []);
  assert.equal(checks.hasPending('b2'), true);
  assert.deepEqual(notices, [checks.AGENT_RUN_SKIP]);
  await checks.retryFolder(folder, () => busy, contextFor);
  assert.deepEqual(calls, []);

  // Once the folder is free, the next clean run end that takes no check of its own checks the first pending
  // session once and shares the result (and the single repair) across both.
  busy = false;
  await checks.finishFolder({
    sessionId: 'b3',
    folder,
    runOwn: true,
    folderBusy: () => busy,
    contextFor: id => recordingContext(calls, queued, id, folder, failed, { isTeam: id === 'b3', onSkipped: reason => notices.push(reason) }),
  });
  assert.deepEqual(calls, [['b1', 'run_turn_checks'], ['b1', 'queue_add']]);
  assert.deepEqual(queued, ['b1']);
  assert.equal(checks.hasPending('b1'), false);
  assert.equal(checks.hasPending('b2'), false);
  assert.deepEqual(notices, [checks.AGENT_RUN_SKIP]);
});

test('teamEndedCleanly and finishFolder handle both clean and unclean team ends', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const flush = async () => {
    for (let i = 0; i < 6; i++) await Promise.resolve();
  };
  const policy = await import('../src/turn-checks-policy.ts');
  assert.equal(checks.teamEndedCleanly, policy.teamEndedCleanly);
  assert.equal(checks.teamEndedCleanly('ready'), true);
  assert.equal(checks.teamEndedCleanly('completed'), true);
  assert.equal(checks.teamEndedCleanly('ready', 'passed'), true);
  assert.equal(checks.teamEndedCleanly('completed', 'accepted'), true);
  assert.equal(checks.teamEndedCleanly('ready', 'asking'), false);
  assert.equal(checks.teamEndedCleanly('completed', 'asking'), false);
  assert.equal(checks.teamEndedCleanly('paused'), false);
  assert.equal(checks.teamEndedCleanly('interrupted'), false);
  assert.equal(checks.teamEndedCleanly('failed'), false);
  assert.equal(checks.teamEndedCleanly('running'), false);
  assert.equal(checks.teamEndedCleanly('waiting'), false);
  assert.equal(checks.teamEndedCleanly(undefined), false);

  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const queued = [];
  const folder = 'path:/team-end';

  // 1) An unclean team end while a check is in flight bumps the folder run generation (discarding the result),
  // marks the folder unclean, and clears its timed retry timer.
  await checks.afterRun('te-pending', recordingContext(calls, queued, 'te-pending', folder, skippedOp));
  assert.equal(checks.hasPending('te-pending'), true);
  calls.length = 0;

  let releaseInFlight;
  const inFlight = checks.finishFolder({
    sessionId: 'te-own',
    folder,
    runOwn: true,
    folderBusy: false,
    contextFor: id => ({
      ...recordingContext(calls, queued, id, folder),
      call: async (command, args) => {
        calls.push([id, command]);
        if (command === 'queue_add') { queued.push(args.sessionId); return { id: 'q' }; }
        if (id === 'te-own') await new Promise(resolve => { releaseInFlight = resolve; });
        return failed;
      },
    }),
  });
  await flush();
  assert.deepEqual(calls, [['te-own', 'run_turn_checks']]);

  // Team pauses / enters Council asking while te-own's check is running.
  await checks.finishFolder({
    sessionId: 'team-lead',
    folder,
    runOwn: checks.teamEndedCleanly('ready', 'asking'),
    folderBusy: false,
    contextFor: id => recordingContext(calls, queued, id, folder, failed, { isTeam: id === 'team-lead' }),
  });
  releaseInFlight();
  await inFlight;
  assert.deepEqual(calls, [['te-own', 'run_turn_checks']]);
  assert.deepEqual(queued, []);
  assert.equal(checks.hasPending('te-own'), true);
  assert.equal(checks.hasPending('te-pending'), true);

  // Neither timed retries nor retryFolder run while the folder stays marked unclean.
  for (let i = 0; i < 4; i++) {
    t.mock.timers.tick(checks.TIMED_RETRY_MS);
    await flush();
  }
  await checks.retryFolder(folder, false, id => recordingContext(calls, queued, id, folder));
  assert.deepEqual(calls, [['te-own', 'run_turn_checks']]);
  assert.deepEqual(queued, []);

  // 2) A clean team end (`completed`, Council not asking) clears the unclean marker and checks the folder once.
  await checks.finishFolder({
    sessionId: 'team-lead',
    folder,
    runOwn: checks.teamEndedCleanly('completed', 'passed'),
    folderBusy: false,
    contextFor: id => recordingContext(calls, queued, id, folder, failed, { isTeam: id === 'team-lead' }),
  });
  assert.deepEqual(calls, [['te-own', 'run_turn_checks'], ['te-pending', 'run_turn_checks'], ['te-pending', 'queue_add']]);
  assert.deepEqual(queued, ['te-pending']);
  assert.equal(checks.hasPending('te-own'), false);
  assert.equal(checks.hasPending('te-pending'), false);
});

test('deferred entries in retryFolder/runTimedRetry match nextFollowUpPass wording and do not burn timed attempts, and forgetSession prunes empty folders', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const flush = async () => {
    for (let i = 0; i < 6; i++) await Promise.resolve();
  };

  memory.clear();
  memory.set('pandacode.turnChecks', 'true');
  const calls = [];
  const prompts = [];
  const givenUp = [];

  // 1) Sole deferred entry checked via retryFolder gets "after your last turn" (`justEndedId = its own id`),
  // while two deferred entries share folder-neutral wording (`justEndedId = undefined`), matching nextFollowUpPass.
  for (const [folder, deferredIds, expectedPattern] of [
    ['path:/def-sole', ['d-sole'], /after your last turn/],
    ['path:/def-pair', ['d-one', 'd-two'], /^Project checks are failing in this folder \(npm test\)\./],
  ]) {
    calls.length = 0;
    prompts.length = 0;
    let releaseHolder;
    const holder = checks.finishFolder({
      sessionId: 'holder',
      folder,
      runOwn: true,
      folderBusy: false,
      contextFor: id => ({
        ...recordingContext(calls, [], id, folder),
        call: async (command, args) => {
          calls.push([id, command]);
          if (command === 'queue_add') { prompts.push([args.sessionId, args.text]); return { id: 'q' }; }
          if (id === 'holder') await new Promise(resolve => { releaseHolder = resolve; });
          return failed;
        },
      }),
    });
    await flush();
    for (const id of deferredIds) {
      await checks.afterRun(id, {
        ...recordingContext(calls, [], id, folder),
        call: async (command, args) => {
          calls.push([id, command]);
          if (command === 'queue_add') { prompts.push([args.sessionId, args.text]); return { id: 'q' }; }
          return failed;
        },
      });
      assert.equal(checks.hasPending(id), true);
    }
    // A stopped sibling cancels the immediate follow-up pass, leaving the deferred entries for the next clean end.
    await checks.finishFolder({
      sessionId: 'stopper',
      folder,
      runOwn: false,
      folderBusy: false,
      contextFor: id => recordingContext(calls, [], id, folder),
    });
    releaseHolder();
    await holder;
    checks.forgetSession('holder');

    // Clean team end triggers retryFolder while the deferred entry still has `deferred: true`.
    await checks.finishFolder({
      sessionId: 'team-end',
      folder,
      runOwn: true,
      folderBusy: false,
      contextFor: id => ({
        ...recordingContext(calls, [], id, folder, failed, { isTeam: id === 'team-end' }),
        call: async (command, args) => {
          calls.push([id, command]);
          if (command === 'queue_add') { prompts.push([args.sessionId, args.text]); return { id: 'q' }; }
          return failed;
        },
      }),
    });
    assert.equal(prompts.length, 1, folder);
    assert.equal(prompts[0][0], deferredIds[0], folder);
    assert.match(prompts[0][1], expectedPattern, folder);
    for (const id of [...deferredIds, 'stopper', 'team-end']) checks.forgetSession(id);
  }

  // 2) A deferred entry chosen in runTimedRetry does NOT increment timed `attempts` before checking `wasDeferred`.
  const timedFolder = 'path:/def-timed';
  calls.length = 0;
  let injected = false;
  const timedCtx = id => ({
    call: async command => {
      calls.push([id, command]);
      if (command === 'run_turn_checks' && id === 'td-def') throw new Error('transient check failure');
      return skippedOp;
    },
    task: { id, projectId: timedFolder },
    folder: timedFolder,
    isTeam: false,
    isBot: false,
    isRunning: false,
    queued: 0,
    onQueued: () => {},
    onSkipped: () => {
      if (!injected && id === 'td-seed') {
        injected = true;
        // Called while `inFlightFolders` still holds `timedFolder`, so `td-def` enters `pending` with `deferred: true`.
        void checks.afterRun('td-def', timedCtx('td-def'));
      }
    },
    onGivenUp: notice => givenUp.push([id, notice]),
    onError: () => {},
  });
  await checks.afterRun('td-seed', timedCtx('td-seed'));
  // Cancel td-seed so `td-def` (`deferred: true`) is first in `pending`, followed by skipped `td-sib`.
  checks.noteManualSend('td-seed');
  await checks.afterRun('td-sib', timedCtx('td-sib'));
  // Note: td-sib's skipped afterRun cleared td-def's deferred flag; re-inject a fresh deferred entry ahead of a sibling:
  checks.forgetSession('td-def');
  checks.forgetSession('td-sib');
  injected = false;
  await checks.afterRun('td-seed', timedCtx('td-seed'));
  checks.noteManualSend('td-seed');
  assert.equal(checks.hasPending('td-def'), true);
  // First timer tick runs td-def (`deferred: true`), which throws without incrementing timed `attempts`.
  calls.length = 0;
  t.mock.timers.tick(checks.TIMED_RETRY_MS);
  await flush();
  assert.deepEqual(calls, [['td-def', 'run_turn_checks']]);
  assert.equal(checks.hasPending('td-def'), false);

  // If `td-sib` now skips in `timedFolder`, it still gets all `MAX_TIMED_RETRIES` (3) timed attempts before giving up
  // (whereas incrementing `attempts` on `td-def` would have left `attempts` nonzero on the folder timer).
  await checks.afterRun('td-sib', timedCtx('td-sib'));
  calls.length = 0;
  for (let attempt = 1; attempt <= checks.MAX_TIMED_RETRIES; attempt++) {
    t.mock.timers.tick(checks.TIMED_RETRY_MS);
    await flush();
    assert.equal(checks.hasPending('td-sib'), attempt < checks.MAX_TIMED_RETRIES);
  }
  assert.equal(calls.length, checks.MAX_TIMED_RETRIES);
  assert.deepEqual(givenUp, [['td-sib', checks.GIVE_UP_NOTICE]]);
  checks.forgetSession('td-sib');

  // 3) `forgetSession` clears `folderRuns` and `uncleanFolders` (`hasFolderState`) once a folder's last session is gone.
  const forgetFolder = 'path:/forget-clean';
  await checks.afterRun('fg-1', recordingContext(calls, [], 'fg-1', forgetFolder, skippedBusy));
  await checks.finishFolder({
    sessionId: 'fg-2',
    folder: forgetFolder,
    runOwn: false,
    folderBusy: false,
    contextFor: id => recordingContext(calls, [], id, forgetFolder),
  });
  assert.equal(checks.hasFolderState(forgetFolder), true);
  checks.forgetSession('fg-1');
  assert.equal(checks.hasFolderState(forgetFolder), true);
  checks.forgetSession('fg-2');
  assert.equal(checks.hasFolderState(forgetFolder), false);
});

test('isOperationBusyRefusal matches both the shared constant and the earlier worktree-operation launch refusal', () => {
  assert.equal(checks.isOperationBusyRefusal(checks.OPERATION_SKIP), true);
  assert.equal(checks.isOperationBusyRefusal('Wait for the active operation in this folder to finish first.'), true);
  assert.equal(checks.isOperationBusyRefusal('Error: Wait for the active operation in this folder to finish first. '), true);
  assert.equal(checks.isOperationBusyRefusal(checks.LEGACY_OPERATION_REFUSAL), true);
  assert.equal(checks.isOperationBusyRefusal('A worktree operation is in progress for this checkout. Try again once it finishes.'), true);
  assert.equal(checks.isOperationBusyRefusal('Error: A worktree operation is in progress for this checkout. Try again once it finishes.'), true);

  // Other refusals (including a Turn-check reservation or ordinary errors) still pause the queue.
  assert.equal(checks.isOperationBusyRefusal('Wait for the project checks to finish first.'), false);
  assert.equal(checks.isOperationBusyRefusal('Wait for the agent to finish first.'), false);
  assert.equal(checks.isOperationBusyRefusal('Usage limit reached'), false);
  assert.equal(checks.isOperationBusyRefusal('Write a message first.'), false);
  assert.equal(checks.isOperationBusyRefusal(''), false);
});
