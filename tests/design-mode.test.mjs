import test from 'node:test';
import assert from 'node:assert/strict';

const memory = new Map();
globalThis.localStorage = {
  getItem: key => memory.get(key) ?? null,
  setItem: (key, value) => memory.set(key, String(value)),
  removeItem: key => memory.delete(key),
};

const {
  DESIGN_MODE_KEY,
  DESIGN_ROUNDS,
  DESIGN_VARIATIONS,
  designModeDefaults,
  designModeForNewThreads,
  designModeNotice,
  designModeProgress,
  designModeStateText,
  designModeSummary,
  designPhaseLabel,
  designSteps,
  designWorkers,
  saveDesignModeDefaults,
  setDesignModeForNewThreads,
} = await import('../src/design-mode.ts');
const {
  createPreviewArchitect,
  DESIGN_DOC_CONFLICT,
  formatDesignDocStamp,
  parseDesignDocStamp,
} = await import('../src/preview-architect.ts');
const { createPreviewDesign } = await import('../src/preview-design.ts');

let nextId = 0;
const designWorker = (phase, round, over = {}) => ({
  id: `dw${++nextId}`,
  name: `Worker ${nextId}`,
  provider: 'codex',
  model: 'gpt-5',
  sessionId: `s${nextId}`,
  profileId: `p${nextId}`,
  status: 'completed',
  assignment: '',
  summary: '',
  dependsOn: [],
  files: [],
  attempt: 1,
  createdAt: 100 * (round + 1) + nextId,
  updatedAt: 100 * (round + 1) + nextId + 10,
  design: { phase, round, label: `${phase} ${nextId}` },
  ...over,
});

const plainWorker = (over = {}) => ({
  id: `pw${++nextId}`,
  name: `Plain ${nextId}`,
  provider: 'claude',
  model: 'claude-sonnet',
  sessionId: `s${nextId}`,
  profileId: `p${nextId}`,
  status: 'completed',
  assignment: '',
  summary: '',
  dependsOn: [],
  files: [],
  attempt: 1,
  createdAt: 500,
  updatedAt: 510,
  ...over,
});

const baseStatus = (over = {}) => ({
  stage: 'waiting',
  hasDesignDoc: false,
  designDocValid: false,
  designDocRefined: false,
  hasTokens: false,
  artboardCount: 0,
  round: 0,
  roundsCompleted: 0,
  roundsTarget: 2,
  variationsCompleted: 0,
  variationsTarget: 3,
  distinctModels: 0,
  implemented: false,
  implementRequired: true,
  notice: null,
  ...over,
});

const makeProgress = (statusOver = {}, configOver = {}, workers = [], extra = {}) => {
  const config = { variations: 3, rounds: 2, implement: true, ...configOver };
  return designModeProgress({
    config: { designMode: config },
    workers,
    designStatus: baseStatus({
      roundsTarget: config.rounds,
      variationsTarget: config.variations,
      implementRequired: config.implement,
      ...statusOver,
    }),
    ...extra,
  });
};

test('defaults, localStorage persistence, and malformed storage fallbacks', () => {
  memory.clear();
  assert.deepEqual([...DESIGN_VARIATIONS], [2, 3, 4, 5]);
  assert.deepEqual([...DESIGN_ROUNDS], [1, 2, 3, 4]);
  assert.deepEqual(designModeDefaults(), { variations: 3, rounds: 2, implement: true });

  saveDesignModeDefaults({ variations: 4, rounds: 3, implement: false });
  assert.deepEqual(designModeDefaults(), { variations: 4, rounds: 3, implement: false });

  memory.set(DESIGN_MODE_KEY, JSON.stringify({ variations: 99, rounds: 3, implement: 'yes' }));
  assert.deepEqual(designModeDefaults(), { variations: 3, rounds: 3, implement: true });

  memory.set(DESIGN_MODE_KEY, JSON.stringify({ variations: 2, rounds: 0, implement: false }));
  assert.deepEqual(designModeDefaults(), { variations: 2, rounds: 2, implement: false });

  memory.set(DESIGN_MODE_KEY, '{broken json');
  assert.deepEqual(designModeDefaults(), { variations: 3, rounds: 2, implement: true });

  memory.set(DESIGN_MODE_KEY, 'null');
  assert.deepEqual(designModeDefaults(), { variations: 3, rounds: 2, implement: true });

  memory.set(DESIGN_MODE_KEY, '["not","an","object"]');
  assert.deepEqual(designModeDefaults(), { variations: 3, rounds: 2, implement: true });
});

test('new-thread toggle persists alongside defaults without clobbering either', () => {
  memory.clear();
  assert.equal(designModeForNewThreads(), false);

  setDesignModeForNewThreads(true);
  saveDesignModeDefaults({ variations: 5, rounds: 1, implement: false });
  assert.equal(designModeForNewThreads(), true);
  assert.deepEqual(designModeDefaults(), { variations: 5, rounds: 1, implement: false });

  setDesignModeForNewThreads(false);
  assert.equal(designModeForNewThreads(), false);
  assert.deepEqual(designModeDefaults(), { variations: 5, rounds: 1, implement: false });
});

test('designWorkers filters current cycle & non-abandoned, groups by round/phase, and counts distinct (provider, model) pairs', () => {
  const summary = designWorkers({
    designSince: 100,
    workers: [
      designWorker('variation', 1, { provider: 'claude', model: 'claude-opus-4-6', createdAt: 220 }),
      designWorker('philosophy', 0, { provider: 'codex', model: 'gpt-5', createdAt: 120 }),
      designWorker('variation', 1, { provider: 'codex', model: 'gpt-5', createdAt: 230 }),
      designWorker('variation', 1, { provider: 'gemini', model: 'gemini-3-pro', createdAt: 240 }),
      designWorker('variation', 1, { provider: 'claude', model: 'CLAUDE-OPUS-4-6', createdAt: 250 }),
      designWorker('critique', 1, { provider: 'opencode', model: 'gpt-5', createdAt: 260 }),
      designWorker('variation', 1, { provider: 'kimi', model: 'k2', abandoned: true, createdAt: 270 }),
      designWorker('philosophy', 0, { provider: 'old', model: 'old-model', createdAt: 50 }),
      plainWorker({ createdAt: 300 }),
    ],
  });

  assert.equal(summary.workers.length, 6);
  assert.deepEqual(
    summary.groups.map(group => `${group.round}:${group.phase}:${group.workers.length}`),
    ['0:philosophy:1', '1:variation:4', '1:critique:1'],
  );
  assert.equal(summary.byPhase.variation.length, 4);
  assert.equal(summary.byPhase.philosophy.length, 1);
  assert.equal(summary.byPhase.critique.length, 1);
  assert.equal(summary.byPhase.system.length, 0);
  // Distinct (provider, model) pairs: codex/gpt-5, claude/claude-opus-4-6, gemini/gemini-3-pro, opencode/gpt-5 => 4.
  assert.equal(summary.distinctModels, 4);
  assert.equal(designPhaseLabel('philosophy'), 'DESIGN.md');
  assert.equal(designPhaseLabel('implement'), 'Implement');
});

test('designWorkers distinctModels counts only completed diversified seats in round >= 1 (matching native)', () => {
  const summary = designWorkers({
    designSince: 100,
    workers: [
      // Excluded: philosophy / implement / round-0 system / non-completed seats on unique models.
      designWorker('philosophy', 0, { provider: 'claude', model: 'phil-only', createdAt: 110 }),
      designWorker('philosophy', 1, { provider: 'claude', model: 'phil-r1', createdAt: 115 }),
      designWorker('system', 0, { provider: 'codex', model: 'sys-r0', createdAt: 120 }),
      designWorker('implement', 2, { provider: 'gemini', model: 'impl-only', createdAt: 130 }),
      designWorker('variation', 1, { provider: 'kimi', model: 'running-var', status: 'running', createdAt: 140 }),
      designWorker('variation', 1, { provider: 'glm', model: 'failed-var', status: 'failed', createdAt: 150 }),
      designWorker('critique', 2, { provider: 'deepseek', model: 'queued-crit', status: 'queued', createdAt: 160 }),
      designWorker('variation', 1, { provider: 'mimo', model: 'stopped-var', status: 'stopped', createdAt: 170 }),
      designWorker('variation', 1, { provider: 'grok', model: 'parked-var', status: 'parked', createdAt: 180 }),
      // Included: completed diversified (variation / critique / system) seats in round >= 1.
      designWorker('variation', 1, { provider: 'claude', model: 'claude-opus-4-6', createdAt: 200 }),
      designWorker('critique', 2, { provider: 'codex', model: 'gpt-5', createdAt: 210 }),
      designWorker('system', 1, { provider: 'opencode', model: 'sys-r1', createdAt: 220 }),
      designWorker('variation', 2, { provider: 'CLAUDE', model: 'CLAUDE-OPUS-4-6', createdAt: 230 }),
    ],
  });

  // All 13 non-abandoned current-cycle seats remain visible in workers/byPhase.
  assert.equal(summary.workers.length, 13);
  assert.equal(summary.byPhase.philosophy.length, 2);
  assert.equal(summary.byPhase.implement.length, 1);
  assert.equal(summary.byPhase.system.length, 2);
  // Only the 3 completed diversified round >= 1 pairs count toward distinctModels.
  assert.equal(summary.distinctModels, 3);
  assert.deepEqual(summary.models, ['claude-opus-4-6', 'gpt-5', 'sys-r1']);

  const fallback = designModeProgress({
    config: { designMode: { variations: 3, rounds: 2, implement: true } },
    designSince: 100,
    workers: [
      designWorker('philosophy', 0, { provider: 'claude', model: 'phil-only', createdAt: 110 }),
      designWorker('system', 0, { provider: 'codex', model: 'sys-r0', createdAt: 120 }),
      designWorker('implement', 2, { provider: 'gemini', model: 'impl-only', createdAt: 130 }),
      designWorker('variation', 1, { provider: 'kimi', model: 'running-var', status: 'running', createdAt: 140 }),
      designWorker('variation', 1, { provider: 'claude', model: 'opus', createdAt: 200 }),
    ],
  });
  assert.ok(fallback);
  assert.equal(fallback.distinctModels, 1);
  assert.equal(fallback.status.distinctModels, 1);
});

test('designModeProgress returns null when off and falls back cleanly when native status is absent', () => {
  assert.equal(designModeProgress({ config: {}, workers: [] }), null);
  assert.equal(designModeProgress({ config: { designMode: null }, workers: [] }), null);

  const fallback = designModeProgress({
    config: { designMode: { variations: 4, rounds: 3, implement: false } },
    workers: [
      designWorker('variation', 1, { provider: 'claude', model: 'opus' }),
      designWorker('variation', 1, { provider: 'codex', model: 'gpt-5' }),
    ],
  });
  assert.ok(fallback);
  assert.equal(fallback.stage, 'waiting');
  assert.equal(fallback.status.variationsTarget, 4);
  assert.equal(fallback.status.roundsTarget, 3);
  assert.equal(fallback.status.implementRequired, false);
  assert.equal(fallback.distinctModels, 2);
});

test('designSteps builds ordered steps for implement: true and implement: false across stages', () => {
  // 1. Philosophy in progress: doc written, tokens still missing
  const phil = makeProgress({ stage: 'philosophy', hasDesignDoc: true, designDocValid: true, hasTokens: false });
  const philSteps = designSteps(phil);
  assert.deepEqual(
    philSteps.map(s => [s.key, s.label, s.state, s.detail]),
    [
      ['philosophy', 'DESIGN.md', 'active', 'Tokens needed'],
      ['exploring', 'Explore', 'pending', null],
      ['refining', 'Refine', 'pending', null],
      ['implementing', 'Implement', 'pending', null],
    ],
  );

  // 2. Philosophy doc invalid
  const invalidDoc = makeProgress({ stage: 'philosophy', hasDesignDoc: true, designDocValid: false, hasTokens: false });
  assert.equal(designSteps(invalidDoc)[0].detail, 'Draft');
  assert.equal(designSteps(invalidDoc)[0].state, 'active');

  // 3. Exploring round 1 (partial)
  const exploring = makeProgress({
    stage: 'exploring',
    hasDesignDoc: true,
    designDocValid: true,
    hasTokens: true,
    round: 1,
    variationsCompleted: 2,
    variationsTarget: 3,
    distinctModels: 2,
  });
  assert.deepEqual(
    designSteps(exploring).map(s => [s.key, s.state, s.detail]),
    [
      ['philosophy', 'done', null],
      ['exploring', 'active', '2/3 · 2 models'],
      ['refining', 'pending', null],
      ['implementing', 'pending', null],
    ],
  );

  // 4. Refining round 2 (needs designDocRefined when roundsTarget >= 2)
  const refiningUnrefined = makeProgress({
    stage: 'refining',
    hasDesignDoc: true,
    designDocValid: true,
    designDocRefined: false,
    hasTokens: true,
    round: 2,
    roundsCompleted: 2,
    roundsTarget: 2,
    variationsCompleted: 3,
    variationsTarget: 3,
    distinctModels: 3,
  });
  const unrefinedSteps = designSteps(refiningUnrefined);
  assert.equal(unrefinedSteps[1].state, 'done');
  assert.equal(unrefinedSteps[1].detail, '3 variations · 3 models');
  assert.equal(unrefinedSteps[2].state, 'active', 'roundsTarget >= 2 requires designDocRefined to mark Refine done');
  assert.equal(unrefinedSteps[2].detail, 'Round 2/2');

  // 5. Refined & implementing
  const implementing = makeProgress({
    stage: 'implementing',
    hasDesignDoc: true,
    designDocValid: true,
    designDocRefined: true,
    hasTokens: true,
    round: 2,
    roundsCompleted: 2,
    roundsTarget: 2,
    variationsCompleted: 3,
    variationsTarget: 3,
    distinctModels: 3,
    implemented: false,
    implementRequired: true,
  });
  assert.deepEqual(
    designSteps(implementing).map(s => [s.key, s.state]),
    [
      ['philosophy', 'done'],
      ['exploring', 'done'],
      ['refining', 'done'],
      ['implementing', 'active'],
    ],
  );

  // 6. Single-round design-only mode omits Implement and does not require designDocRefined
  const designOnly = makeProgress(
    {
      stage: 'complete',
      hasDesignDoc: true,
      designDocValid: true,
      designDocRefined: false,
      hasTokens: true,
      round: 1,
      roundsCompleted: 1,
      roundsTarget: 1,
      variationsCompleted: 2,
      variationsTarget: 2,
      distinctModels: 1,
      implemented: false,
      implementRequired: false,
    },
    { variations: 2, rounds: 1, implement: false },
  );
  const onlySteps = designSteps(designOnly);
  assert.equal(onlySteps.length, 3);
  assert.deepEqual(
    onlySteps.map(s => [s.key, s.state, s.detail]),
    [
      ['philosophy', 'done', null],
      ['exploring', 'done', '2/2 · 1 model'],
      ['refining', 'done', 'Round 1/1'],
    ],
  );
});

test('refinement stays current until native advances and later rounds use cumulative variation counts', () => {
  const status = {
    stage: 'refining',
    hasDesignDoc: true,
    designDocValid: true,
    designDocRefined: true,
    hasTokens: true,
    round: 2,
    roundsCompleted: 2,
    variationsCompleted: 6,
    distinctModels: 1,
  };
  const steps = designSteps(makeProgress(status));
  assert.deepEqual(steps.filter(s => s.state === 'active').map(s => [s.key, s.detail]), [['refining', 'Round 2/2']]);
  assert.equal(steps[1].detail, '6 variations · 1 model');
  assert.equal(designSteps(makeProgress({ ...status, round: 1 }))[1].detail, '6 variations · 1 model');
  assert.equal(
    designModeStateText(makeProgress({ ...status, stage: 'exploring' }), { status: 'running' }),
    'Round 2 of 2 · exploring 6 variations',
  );
});

test('preview Design Mode waits for a brief, resumes implementation, and stops only its own seats', t => {
  memory.clear();
  const parent = { id: 'preview-design', provider: 'codex', model: 'gpt-5', status: 'idle' };
  let messageId = 0;
  const architect = createPreviewArchitect({
    parent: () => parent,
    assertIdle() {},
    append() {},
    emit() {},
    agent() {},
    models: () => [],
    nextMessageId: () => ++messageId,
  });
  const config = { auto: true, workers: [], maxParallel: 0, maxRounds: 8, maxAssignments: 24, workspace: 'shared', summaryLimit: 3072 };
  const mode = { variations: 3, rounds: 2, implement: true };
  architect.configure(parent.id, config);
  architect.setDesignMode(parent.id, mode);
  assert.throws(() => architect.designModeAdvance(parent.id), /send a message to start/i);
  assert.throws(() => architect.designModeAccept(parent.id), /send a message to start/i);
  assert.equal(architect.get(parent.id).designStatus.stage, 'waiting');

  const seeded = architect.seedDesignMode(parent.id, 'philosophy');
  const accepted = architect.designModeAccept(parent.id);
  assert.equal(accepted.designStatus.stage, 'accepted');
  for (const seat of seeded.workers) {
    const stopped = accepted.workers.find(worker => worker.id === seat.id);
    assert.equal(stopped.status, 'stopped');
    assert.equal(stopped.abandoned, true);
  }

  t.mock.method(globalThis, 'setTimeout', () => 0);
  globalThis.window = { setTimeout };
  t.after(() => { delete globalThis.window; });
  architect.start(parent.id, 'Ordinary assignment');
  const mixed = architect.designModeAccept(parent.id);
  const plain = mixed.workers.find(worker => !worker.design);
  assert.equal(plain.status, 'running');
  assert.equal(plain.abandoned, undefined);
  assert.equal(mixed.status, 'running');

  architect.seedDesignMode(parent.id, 'implementing');
  assert.equal(architect.setDesignMode(parent.id, { ...mode, implement: false }).designStatus.stage, 'complete');
  assert.equal(architect.setDesignMode(parent.id, mode).designStatus.stage, 'implementing');
});

test('designModeStateText covers all active stages and idle/paused/stopped/failed/interrupted states', () => {
  const activeRun = { status: 'running' };
  assert.equal(designModeStateText(makeProgress({ stage: 'waiting' }), activeRun), 'Waiting to start design');
  assert.equal(designModeStateText(makeProgress({ stage: 'philosophy' }), activeRun), 'Authoring DESIGN.md & tokens');
  assert.equal(
    designModeStateText(makeProgress({ stage: 'philosophy', hasDesignDoc: true, hasTokens: false }), activeRun),
    'Authoring design tokens',
  );
  assert.equal(
    designModeStateText(
      makeProgress({ stage: 'exploring', round: 1, roundsTarget: 2, variationsCompleted: 2, variationsTarget: 3 }),
      activeRun,
    ),
    'Round 1 of 2 · exploring 2/3 variations',
  );
  assert.equal(
    designModeStateText(makeProgress({ stage: 'refining', round: 2, roundsTarget: 2 }), activeRun),
    'Round 2 of 2 · refining philosophy',
  );
  assert.equal(designModeStateText(makeProgress({ stage: 'implementing' }), activeRun), 'Implementing finalized design');
  assert.equal(
    designModeStateText(makeProgress({ stage: 'complete', implementRequired: true }), { status: 'completed' }),
    'Design implemented',
  );
  assert.equal(
    designModeStateText(makeProgress({ stage: 'complete', implementRequired: false }), { status: 'completed' }),
    'Design complete',
  );
  assert.equal(
    designModeStateText(makeProgress({ stage: 'accepted' }), { status: 'completed' }),
    'Design accepted',
  );

  // Idle / non-running team states never claim active work
  assert.equal(designModeStateText(makeProgress({ stage: 'waiting' }), { status: 'ready' }), 'Ready for design brief');
  assert.equal(
    designModeStateText(makeProgress({ stage: 'waiting' }), { status: 'paused' }),
    'Paused before design started',
  );
  assert.equal(
    designModeStateText(makeProgress({ stage: 'exploring', round: 1, roundsTarget: 2 }), { status: 'paused' }),
    'Paused · round 1 of 2',
  );
  assert.equal(
    designModeStateText(makeProgress({ stage: 'exploring', round: 1, roundsTarget: 2 }), {
      status: 'paused',
      error: 'Team stopped. Resume explicitly to retry unfinished work.',
    }),
    'Stopped · round 1 of 2',
  );
  assert.equal(
    designModeStateText(makeProgress({ stage: 'philosophy' }), { status: 'failed' }),
    'Failed · DESIGN.md',
  );
  assert.equal(
    designModeStateText(makeProgress({ stage: 'implementing' }), { status: 'interrupted' }),
    'Interrupted · implementation',
  );
  assert.equal(
    designModeStateText(makeProgress({ stage: 'refining', round: 2, roundsTarget: 2 }), { status: 'completed' }),
    'Finished during refinement',
  );
});

test('designModeNotice and designModeSummary format cleanly', () => {
  assert.equal(designModeNotice({ designStatus: null }), null);
  assert.equal(designModeNotice({ designStatus: baseStatus({ notice: '' }) }), null);
  assert.equal(
    designModeNotice({ designStatus: baseStatus({ notice: 'Waiting for 1 more variation before refining.' }) }),
    'Waiting for 1 more variation before refining.',
  );

  assert.equal(designModeSummary({ variations: 3, rounds: 2, implement: true }), '3 variations · 2 rounds · Implement');
  assert.equal(designModeSummary({ variations: 3, rounds: 2, implement: false }), '3 variations · 2 rounds · Design only');
  assert.equal(designModeSummary({ variations: 2, rounds: 1, implement: true }), '2 variations · 1 round · Implement');
});

test('designSteps keeps Explore current until the native stage advances', () => {
  const noBoards = makeProgress({
    stage: 'exploring',
    hasDesignDoc: true,
    designDocValid: true,
    hasTokens: true,
    round: 1,
    roundsCompleted: 0,
    artboardCount: 0,
    variationsCompleted: 3,
    variationsTarget: 3,
    distinctModels: 3,
  });
  assert.equal(designSteps(noBoards)[1].state, 'active');

  const priorCycleBoard = makeProgress({
    stage: 'exploring',
    hasDesignDoc: true,
    designDocValid: true,
    hasTokens: true,
    round: 1,
    roundsCompleted: 1,
    artboardCount: 1,
    hasCycleArtboards: false,
    variationsCompleted: 3,
    variationsTarget: 3,
    distinctModels: 3,
  });
  const steps = designSteps(priorCycleBoard);
  assert.deepEqual(steps.filter(step => step.state === 'active').map(step => step.key), ['exploring']);
  assert.equal(steps[2].state, 'pending');
  const accepted = designSteps(makeProgress({ ...priorCycleBoard.status, stage: 'accepted' }));
  assert.equal(accepted[1].state, 'pending');
});

test('designSteps keeps uncompleted steps pending on early Accept & finish', () => {
  const earlyAccepted = makeProgress({
    stage: 'accepted',
    hasDesignDoc: false,
    designDocValid: false,
    hasTokens: false,
    round: 0,
    roundsCompleted: 0,
    artboardCount: 0,
    variationsCompleted: 0,
    variationsTarget: 3,
    distinctModels: 0,
    implemented: false,
    implementRequired: true,
  });
  assert.deepEqual(
    designSteps(earlyAccepted).map(s => [s.key, s.state, s.detail]),
    [
      ['philosophy', 'pending', null],
      ['exploring', 'pending', null],
      ['refining', 'pending', null],
      ['implementing', 'pending', null],
    ],
  );

  const midExploreAccepted = makeProgress({
    stage: 'accepted',
    hasDesignDoc: true,
    designDocValid: true,
    hasTokens: true,
    round: 1,
    roundsCompleted: 0,
    artboardCount: 1,
    variationsCompleted: 1,
    variationsTarget: 3,
    distinctModels: 1,
    implemented: false,
    implementRequired: true,
  });
  assert.deepEqual(
    designSteps(midExploreAccepted).map(s => [s.key, s.state, s.detail]),
    [
      ['philosophy', 'done', null],
      ['exploring', 'pending', '1/3 · 1 model'],
      ['refining', 'pending', null],
      ['implementing', 'pending', null],
    ],
  );
});

test('designSteps marks bypassed steps skipped when skippedToImplement is true', () => {
  const skippedEarly = makeProgress({
    stage: 'implementing',
    hasDesignDoc: false,
    designDocValid: false,
    hasTokens: false,
    round: 0,
    roundsCompleted: 0,
    artboardCount: 0,
    variationsCompleted: 0,
    variationsTarget: 3,
    distinctModels: 0,
    implemented: false,
    implementRequired: true,
    skippedToImplement: true,
  });
  assert.deepEqual(
    designSteps(skippedEarly).map(s => [s.key, s.state, s.detail]),
    [
      ['philosophy', 'skipped', null],
      ['exploring', 'skipped', null],
      ['refining', 'skipped', null],
      ['implementing', 'active', null],
    ],
  );

  const skippedDraftDoc = makeProgress({
    stage: 'implementing',
    hasDesignDoc: true,
    designDocValid: false,
    hasTokens: false,
    round: 0,
    roundsCompleted: 0,
    artboardCount: 0,
    variationsCompleted: 0,
    variationsTarget: 3,
    distinctModels: 0,
    implemented: false,
    implementRequired: true,
    skippedToImplement: true,
  });
  assert.deepEqual(
    designSteps(skippedDraftDoc).map(s => [s.key, s.state, s.detail]),
    [
      ['philosophy', 'skipped', null],
      ['exploring', 'skipped', null],
      ['refining', 'skipped', null],
      ['implementing', 'active', null],
    ],
  );

  const skippedRefine = makeProgress({
    stage: 'implementing',
    hasDesignDoc: true,
    designDocValid: true,
    designDocRefined: false,
    hasTokens: true,
    round: 1,
    roundsCompleted: 1,
    roundsTarget: 2,
    artboardCount: 3,
    variationsCompleted: 3,
    variationsTarget: 3,
    distinctModels: 3,
    implemented: false,
    implementRequired: true,
    skippedToImplement: true,
  });
  assert.deepEqual(
    designSteps(skippedRefine).map(s => [s.key, s.state, s.detail]),
    [
      ['philosophy', 'done', null],
      ['exploring', 'done', '3/3 · 3 models'],
      ['refining', 'skipped', null],
      ['implementing', 'active', null],
    ],
  );

  const completedAfterSkip = makeProgress({
    stage: 'complete',
    hasDesignDoc: true,
    designDocValid: true,
    designDocRefined: false,
    hasTokens: true,
    round: 1,
    roundsCompleted: 1,
    roundsTarget: 2,
    artboardCount: 3,
    variationsCompleted: 3,
    variationsTarget: 3,
    distinctModels: 3,
    implemented: true,
    implementRequired: true,
    skippedToImplement: true,
  });
  assert.deepEqual(
    designSteps(completedAfterSkip).map(s => [s.key, s.state]),
    [
      ['philosophy', 'done'],
      ['exploring', 'done'],
      ['refining', 'skipped'],
      ['implementing', 'done'],
    ],
  );
});

test('preview DESIGN.md validation ignores headings and pillar terms inside code and HTML', () => {
  const design = createPreviewDesign();
  const intro = '# Philosophy\n\n## Typography\n\n### Intent\n\n' + 'Use a consistent visual language. '.repeat(15);
  const validates = suffix => {
    design.setDesignDoc(intro + '\n\n' + suffix);
    return design.systemRead().designDocValid;
  };
  for (const tag of ['pre', 'script', 'style', 'textarea']) {
    assert.equal(validates(`<${tag.toUpperCase()} data-example="true">\n# Components\n</${tag}>\n`), false, tag);
  }
  assert.equal(validates('<!--\n# Components\n-->'), false);
  assert.equal(validates('    # Components'), false);
  assert.equal(validates('~~~markdown\n# Components\n~~~'), false);
  assert.equal(validates('Use `<!--` here, then describe the components.'), true);
  assert.equal(validates('Use ``literal <!--\nmarker`` and describe the components.'), true);
  assert.equal(validates('Use `unmatched <!-- and describe the components.'), false);
  assert.equal(validates('    <!--\n\nDescribe the components.'), true);
  assert.equal(validates('~~~markdown\n<!--\n~~~\n\nDescribe the components.'), true);
  design.setDesignDoc('# Philosophy\n\n## Typography\n\n<!--\n# Components\n-->\n\n' + 'Describe the components. '.repeat(20));
  assert.equal(design.systemRead().designDocValid, false);

  // ATX headings consisting only of trailing hashes (e.g. "# ###") do not count as headings,
  // while headings with text before trailing hashes ("### Components ###") do.
  const body = 'Describe the visual philosophy, color tokens, typography, and layout components. '.repeat(8);
  design.setDesignDoc(`# Philosophy\n\n## Typography\n\n# ###\n\n${body}`);
  assert.equal(design.systemRead().designDocValid, false, '# ### must not count as a third heading');
  design.setDesignDoc(`# Philosophy\n\n## Typography\n\n### Components ###\n\n${body}`);
  assert.equal(design.systemRead().designDocValid, true, '### Components ### must count as a valid heading');
});

test('refineDone matches native Rust for single-round implement, diversity, and unrefined DESIGN.md', () => {
  // Single-round with implementRequired: true still requires designDocRefined before Refine is done.
  const singleRoundImplUnrefined = makeProgress(
    {
      stage: 'implementing',
      hasDesignDoc: true,
      designDocValid: true,
      designDocRefined: false,
      hasTokens: true,
      artboardCount: 2,
      hasCycleArtboards: true,
      round: 1,
      roundsCompleted: 1,
      roundsTarget: 1,
      variationsCompleted: 2,
      variationsTarget: 2,
      distinctModels: 2,
      implemented: false,
      implementRequired: true,
      skippedToImplement: true,
    },
    { variations: 2, rounds: 1, implement: true },
  );
  assert.equal(designSteps(singleRoundImplUnrefined)[2].state, 'skipped');

  const singleRoundImplAccepted = makeProgress(
    {
      ...singleRoundImplUnrefined.status,
      stage: 'accepted',
      skippedToImplement: false,
    },
    { variations: 2, rounds: 1, implement: true },
  );
  assert.equal(designSteps(singleRoundImplAccepted)[2].state, 'pending');

  // Once DESIGN.md is refined, single-round implement marks Refine done.
  const singleRoundImplRefined = makeProgress(
    {
      ...singleRoundImplUnrefined.status,
      designDocRefined: true,
    },
    { variations: 2, rounds: 1, implement: true },
  );
  assert.equal(designSteps(singleRoundImplRefined)[2].state, 'done');

  // Even design-only single-round requires at least 1 distinct model to mark Refine done.
  const zeroModelsAccepted = makeProgress(
    {
      stage: 'accepted',
      hasDesignDoc: true,
      designDocValid: true,
      designDocRefined: false,
      hasTokens: true,
      artboardCount: 2,
      hasCycleArtboards: true,
      round: 1,
      roundsCompleted: 1,
      roundsTarget: 1,
      variationsCompleted: 2,
      variationsTarget: 2,
      distinctModels: 0,
      implemented: false,
      implementRequired: false,
    },
    { variations: 2, rounds: 1, implement: false },
  );
  assert.equal(designSteps(zeroModelsAccepted)[2].state, 'pending');
});

test('preview architect strips designMode and council before profile comparison and lastSetup persistence', () => {
  memory.clear();
  const parent = { id: 'preview-profile-strip', provider: 'codex', model: 'gpt-5', status: 'idle', updatedAt: 1 };
  let messageId = 0;
  const architect = createPreviewArchitect({
    parent: () => parent,
    assertIdle() {},
    append() {},
    emit() {},
    agent() {},
    models: () => [],
    nextMessageId: () => ++messageId,
  });
  const baseConfig = {
    workers: [{ id: 'w1', name: 'Worker 1', provider: 'codex', model: 'gpt-5', reasoningEffort: null }],
    maxParallel: 0,
    maxRounds: 8,
    maxAssignments: 24,
    workspace: 'shared',
    summaryLimit: 3072,
  };
  const selection = { provider: 'codex', model: 'gpt-5', reasoningEffort: null };
  const lib = architect.saveProfile(null, 'Design team', { architect: selection, config: baseConfig });
  const profileId = lib.profiles[0].id;
  // Passing designMode / council alongside the saved profile must still match the profile, and configuring
  // this task's team never writes the default for new tasks.
  architect.configure(
    parent.id,
    {
      ...baseConfig,
      designMode: { variations: 3, rounds: 2, implement: true },
      council: { target: 9, maxRounds: 2, reviewers: 2 },
    },
    selection,
    profileId,
  );
  const untouched = architect.profiles();
  assert.equal(untouched.enabled, false);
  assert.equal(untouched.activeProfileId, null);
  assert.equal(untouched.lastSetup, null);
  // The explicit default is the one that stores a setup, and it never keeps the per-task modes.
  const saved = architect.setTeamDefault(
    {
      architect: selection,
      config: { ...baseConfig, designMode: { variations: 3, rounds: 2, implement: true }, council: { target: 9, maxRounds: 2, reviewers: 2 } },
    },
    profileId,
  );
  assert.equal(saved.enabled, true);
  assert.equal(saved.activeProfileId, profileId);
  assert.equal(saved.lastSetup?.config.designMode, undefined);
  assert.equal(saved.lastSetup?.config.council, undefined);
});

test('preview DESIGN.md stamp parser matches native strict JSON and two-segment newline contract', () => {
  const jsonStamp = formatDesignDocStamp('preview:project-1', 42, 'json');
  assert.deepEqual(parseDesignDocStamp(jsonStamp), {
    checkoutId: 'preview:project-1',
    modified: 42,
    format: 'json',
  });
  assert.deepEqual(parseDesignDocStamp('  {"checkoutId":"preview:p1","modified":0}'), {
    checkoutId: 'preview:p1',
    modified: 0,
    format: 'json',
  });

  const newlineStamp = formatDesignDocStamp('preview:project-1', 42, 'newline');
  assert.equal(newlineStamp, 'preview:project-1\n42');
  assert.deepEqual(parseDesignDocStamp(newlineStamp), {
    checkoutId: 'preview:project-1',
    modified: 42,
    format: 'newline',
  });

  const invalid = [
    '',
    'garbage',
    'preview:p1',
    '\n42',
    'preview:p1\n0',
    'preview:p1\n-1',
    'preview:p1\n01',
    'preview:p1\n42\nextra',
    'preview:p1\n42\n',
    'preview:p1\n1.5',
    'preview:p1\n1e2',
    '{broken',
    '[]',
    '{"checkoutId":"","modified":1}',
    '{"checkoutId":"preview:p1","modified":-1}',
    '{"checkoutId":"preview:p1","modified":1.5}',
    '{"checkoutId":"preview:p1","modified":"1"}',
  ];
  for (const raw of invalid) {
    assert.throws(() => parseDesignDocStamp(raw), { message: DESIGN_DOC_CONFLICT }, `should reject ${JSON.stringify(raw)}`);
  }
});

test('preview architect system phase worker scope includes tokens.json and tokens.css', () => {
  memory.clear();
  const parent = { id: 'preview-system-scope', provider: 'codex', model: 'gpt-5', status: 'idle', updatedAt: 1 };
  let messageId = 0;
  const architect = createPreviewArchitect({
    parent: () => parent,
    assertIdle() {},
    append() {},
    emit() {},
    agent() {},
    models: () => [],
    nextMessageId: () => ++messageId,
  });
  const seeded = architect.seedDesignMode(parent.id, 'philosophy');
  const systemWorker = seeded.workers.find(worker => worker.design?.phase === 'system');
  assert.ok(systemWorker);
  assert.deepEqual(systemWorker.files, ['.pandacode/design/tokens.json', '.pandacode/design/tokens.css']);
});

test('modelsReady: false keeps Refine skipped on Skip to implement and pending on early Accept & finish', () => {
  const base = {
    hasDesignDoc: true,
    designDocValid: true,
    designDocRefined: true,
    hasTokens: true,
    artboardCount: 3,
    hasCycleArtboards: true,
    round: 2,
    roundsCompleted: 2,
    roundsTarget: 2,
    variationsCompleted: 3,
    variationsTarget: 3,
    distinctModels: 1,
    modelsReady: false,
    implemented: false,
    implementRequired: true,
  };

  // Native rejected refinement for insufficient model diversity -> Skip to implement marks Refine skipped, never done
  const skipped = makeProgress({ ...base, stage: 'implementing', skippedToImplement: true });
  assert.equal(designSteps(skipped)[2].state, 'skipped');

  // Completing after skip keeps Refine skipped
  const completedAfterSkip = makeProgress({ ...base, stage: 'complete', implemented: true, skippedToImplement: true });
  assert.equal(designSteps(completedAfterSkip)[2].state, 'skipped');

  // Early Accept & finish keeps Refine pending, never done
  const earlyAccepted = makeProgress({ ...base, stage: 'accepted' });
  assert.equal(designSteps(earlyAccepted)[2].state, 'pending');

  // Even design-only single-round keeps Refine pending when modelsReady is false
  const designOnlyNotReady = makeProgress(
    {
      ...base,
      stage: 'accepted',
      round: 1,
      roundsCompleted: 1,
      roundsTarget: 1,
      implementRequired: false,
      modelsReady: false,
    },
    { variations: 2, rounds: 1, implement: false },
  );
  assert.equal(designSteps(designOnlyNotReady)[2].state, 'pending');

  // Once native reports modelsReady: true, Refine marks done
  const ready = makeProgress({ ...base, stage: 'implementing', skippedToImplement: true, modelsReady: true });
  assert.equal(designSteps(ready)[2].state, 'done');

  // Preview architect populates modelsReady accurately per preset
  memory.clear();
  const parent = { id: 'preview-models-ready', provider: 'codex', model: 'gpt-5', status: 'idle', updatedAt: 1 };
  let messageId = 0;
  const architect = createPreviewArchitect({
    parent: () => parent,
    assertIdle() {},
    append() {},
    emit() {},
    agent() {},
    models: () => [],
    nextMessageId: () => ++messageId,
  });
  assert.equal(architect.seedDesignMode(parent.id, 'philosophy').designStatus.modelsReady, false);
  assert.equal(architect.seedDesignMode(parent.id, 'exploring').designStatus.modelsReady, false);
  assert.equal(architect.seedDesignMode(parent.id, 'refining').designStatus.modelsReady, true);
  assert.equal(architect.seedDesignMode(parent.id, 'implementing').designStatus.modelsReady, true);
  assert.equal(architect.seedDesignMode(parent.id, 'complete').designStatus.modelsReady, true);
  assert.equal(architect.seedDesignMode(parent.id, 'accepted').designStatus.modelsReady, true);
});

test('preview architect parity: advance stops pre-impl workers and refuses implementing/asking, accept preserves Council asking error, rules-only hasTokens is false, implement worker uses round 0', () => {
  memory.clear();
  const parent = { id: 'preview-parity', provider: 'codex', model: 'gpt-5', status: 'idle', updatedAt: 1 };
  let messageId = 0;
  let currentSystem = undefined;
  const architect = createPreviewArchitect({
    parent: () => parent,
    assertIdle() {},
    append() {},
    emit() {},
    agent() {},
    models: () => [],
    designSystem: () => currentSystem,
    nextMessageId: () => ++messageId,
  });

  // 1. seedDesignMode assigns round: 0 to implement worker in both implementing and complete presets
  for (const preset of ['implementing', 'complete']) {
    const seeded = architect.seedDesignMode(parent.id, preset);
    const implWorker = seeded.workers.find(w => w.design?.phase === 'implement');
    assert.ok(implWorker, `${preset} should include an implement worker`);
    assert.equal(implWorker.design.round, 0, `${preset} implement worker must use round 0`);
  }

  // 2. designModeAdvance refuses when already in implementing stage
  architect.seedDesignMode(parent.id, 'implementing');
  assert.throws(
    () => architect.designModeAdvance(parent.id),
    /already passed exploration and refinement/i,
  );

  // 3. designModeAdvance stops unsettled pre-implementation design workers
  const exploring = architect.seedDesignMode(parent.id, 'exploring');
  const runningPreImpl = exploring.workers.filter(w => w.design?.phase !== 'implement' && w.status === 'running');
  assert.ok(runningPreImpl.length > 0);
  const advanced = architect.designModeAdvance(parent.id);
  assert.equal(advanced.designStatus.stage, 'implementing');
  assert.equal(advanced.designStatus.skippedToImplement, true);
  for (const seat of runningPreImpl) {
    const stopped = advanced.workers.find(w => w.id === seat.id);
    assert.equal(stopped.status, 'stopped');
    assert.equal(stopped.abandoned, true);
  }
  const completedPreImpl = exploring.workers.filter(w => w.status === 'completed');
  for (const seat of completedPreImpl) {
    const kept = advanced.workers.find(w => w.id === seat.id);
    assert.equal(kept.status, 'completed');
    assert.equal(kept.abandoned, undefined);
  }

  // 4. Council asking: designModeAdvance refuses; designModeAccept preserves team.snapshot.error
  architect.seedDesignMode(parent.id, 'exploring');
  architect.setCouncil(parent.id, { target: 9.5, maxRounds: 5, reviewers: 2 });
  architect.councilSeat(parent.id, { round: 1, lens: 'Correctness', score: 8.2 });
  const asking = architect.councilAsk(parent.id);
  assert.equal(asking.councilStatus.state, 'asking');
  assert.ok(asking.error, 'councilAsk should set a refusal error');
  const askingError = asking.error;

  assert.throws(
    () => architect.designModeAdvance(parent.id),
    /Answer Council's question before advancing Design Mode/i,
  );

  const acceptedDuringAsking = architect.designModeAccept(parent.id);
  assert.equal(acceptedDuringAsking.designStatus.stage, 'accepted');
  assert.equal(acceptedDuringAsking.error, askingError);

  // 5. get() sets design.hasTokens from verified parseable tokens, NOT true for rules-only system.md
  architect.seedDesignMode(parent.id, 'philosophy');
  const validDoc = '# Design Philosophy\n\n## Visual Foundations\n\n## Components\n\n' + 'Intentional color, typography, and layout guidance. '.repeat(12);
  const baseDesign = createPreviewDesign();
  const validSystem = baseDesign.systemRead();
  currentSystem = {
    ...validSystem,
    hasSystem: true,
    hasTokens: false,
    hasDesignDoc: true,
    designDocValid: true,
    designDoc: validDoc,
    rules: '# Rules-only system.md',
  };
  const rulesOnlyExplicit = architect.get(parent.id);
  assert.equal(rulesOnlyExplicit.designStatus.hasTokens, false);
  assert.equal(rulesOnlyExplicit.designStatus.stage, 'philosophy');

  currentSystem = {
    hasSystem: true,
    modified: 1,
    tokens: validSystem.tokens,
    tokensCss: '',
    rules: '# Rules-only system.md without tokensCss',
    hasDesignDoc: true,
    designDocValid: true,
    designDoc: validDoc,
  };
  const rulesOnlyEmptyCss = architect.get(parent.id);
  assert.equal(rulesOnlyEmptyCss.designStatus.hasTokens, false);
  assert.equal(rulesOnlyEmptyCss.designStatus.stage, 'philosophy');

  currentSystem = {
    ...validSystem,
    hasSystem: true,
    hasTokens: true,
    hasDesignDoc: true,
    designDocValid: true,
    designDoc: validDoc,
  };
  const verifiedTokens = architect.get(parent.id);
  assert.equal(verifiedTokens.designStatus.hasTokens, true);
  assert.equal(verifiedTokens.designStatus.stage, 'exploring');
});

test('preview design systemSave enforces DESIGN.md CAS when overwriting an existing DESIGN.md', () => {
  const design = createPreviewDesign();
  const snap = design.systemRead();
  // Creating DESIGN.md when absent works without expectedDesignDocModified
  const created = design.systemSave(snap.tokens, snap.rules, snap.modified, false, '# Initial DESIGN.md');
  assert.equal(created.hasDesignDoc, true);
  assert.ok(created.designDocModified > 0);

  // Overwriting existing DESIGN.md without expectedDesignDocModified is refused with conflict
  assert.throws(
    () => design.systemSave(created.tokens, created.rules, created.modified, false, '# Blind overwrite'),
    { message: DESIGN_DOC_CONFLICT },
  );

  // Supplying matching expectedDesignDocModified succeeds
  const updated = design.systemSave(
    created.tokens,
    created.rules,
    created.modified,
    false,
    '# Checked overwrite',
    created.designDocModified,
  );
  assert.equal(updated.designDoc, '# Checked overwrite');

  // Unverified DESIGN.md can be repaired with repairDesignDocUnverified = true even without expectedDesignDocModified
  design.setDesignDoc('', { unverified: true, warning: 'DESIGN.md is unreadable.' });
  const unverified = design.systemRead();
  assert.throws(
    () => design.systemSave(unverified.tokens, unverified.rules, unverified.modified, false, '# Blocked repair'),
    /could not be verified/i,
  );
  const repaired = design.systemSave(unverified.tokens, unverified.rules, unverified.modified, false, '# Repaired', undefined, true);
  assert.equal(repaired.designDoc, '# Repaired');
  assert.equal(repaired.designDocUnverified, undefined);
});

test('an out-of-range latest round reports actual completions without assuming first-round variations', () => {
  const status = { round: 9, roundsCompleted: 1, roundsTarget: 2, variationsCompleted: 2, variationsTarget: 3 };
  const exploring = makeProgress({ ...status, stage: 'exploring' });
  assert.equal(designModeStateText(exploring), 'Exploring 2 variations · 1 of 2 rounds complete');
  assert.equal(designModeStateText(exploring, { status: 'paused' }), 'Paused · 1 of 2 rounds complete');
  assert.equal(designSteps(exploring)[1].detail, '2 variations');
  const refining = makeProgress({ ...status, stage: 'refining', roundsCompleted: 0 });
  assert.equal(designModeStateText(refining), 'Refining design philosophy · 0 of 2 rounds complete');
  assert.equal(designSteps(refining)[2].detail, '0 of 2 rounds complete');
});

test('worker history puts implementation last and orders each group by creation', () => {
  const first = designWorker('variation', 1);
  const second = designWorker('variation', 1);
  const implementation = designWorker('implement', 0);
  const history = designWorkers({ workers: [implementation, second, first] });
  assert.deepEqual(history.groups.flatMap(group => group.workers), [first, second, implementation]);
});
