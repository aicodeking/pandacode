import test from 'node:test';
import assert from 'node:assert/strict';
import { resolvedEffort } from '../src/effort-label.ts';

const efforts = [
  { id: 'low', name: 'Low', description: '' },
  { id: 'medium', name: 'Medium', description: '' },
  { id: 'high', name: 'High', description: '' },
];

const model = (overrides = {}) => ({
  id: 'model',
  name: 'Model',
  description: '',
  reasoningEfforts: efforts,
  ...overrides,
});

test('the harness-report label names the value and the harness when PandaCode set nothing', () => {
  assert.deepEqual(resolvedEffort(null, model({ defaultReasoningEffort: 'high' }), 'OpenCode'), {
    label: 'High · OpenCode',
    source: 'harness',
    value: 'high',
  });
  assert.deepEqual(resolvedEffort(undefined, model({ defaultReasoningEffort: 'low' }), 'Claude'), {
    label: 'Low · Claude',
    source: 'harness',
    value: 'low',
  });
});

test('an acknowledged override reads Explicit, and one the harness has not reported stays bare', () => {
  assert.deepEqual(resolvedEffort('high', model({ defaultReasoningEffort: 'high' }), 'Codex'), {
    label: 'High · Explicit',
    source: 'explicit',
    value: 'high',
  });
  // A stale or different report is not an acknowledgement: show the request as it was before.
  assert.deepEqual(resolvedEffort('high', model({ defaultReasoningEffort: 'medium' }), 'Codex'), {
    label: 'High',
    source: 'explicit',
    value: 'high',
  });
  assert.deepEqual(resolvedEffort('medium', model(), 'Codex'), {
    label: 'Medium',
    source: 'explicit',
    value: 'medium',
  });
});

test('an override survives a model with no advertised levels, named as stored', () => {
  // Nothing to look the level up in, so it reads as the stored id, exactly as before.
  assert.deepEqual(resolvedEffort('high', model({ reasoningEfforts: [] }), 'Kimi'), {
    label: 'high',
    source: 'explicit',
    value: 'high',
  });
  assert.deepEqual(resolvedEffort('xhigh', undefined, 'Kimi'), {
    label: 'xhigh',
    source: 'explicit',
    value: 'xhigh',
  });
});

test('a model with levels but no report says Default · Unknown instead of guessing', () => {
  assert.deepEqual(resolvedEffort(null, model(), 'Pi'), {
    label: 'Default · Unknown',
    source: 'unknown',
    value: null,
  });
  // A harness that reports the word "default" itself tells us nothing either.
  assert.deepEqual(resolvedEffort(null, model({ defaultReasoningEffort: 'default' }), 'Qwen Code'), {
    label: 'Default · Unknown',
    source: 'unknown',
    value: null,
  });
  assert.deepEqual(resolvedEffort(null, model({ defaultReasoningEffort: '  ' }), 'Codex'), {
    label: 'Default · Unknown',
    source: 'unknown',
    value: null,
  });
});

test('a model without an effort dimension shows no pill at all', () => {
  assert.equal(resolvedEffort(null, model({ reasoningEfforts: [] }), 'Kimi'), null);
  assert.equal(resolvedEffort(null, undefined, 'Kimi'), null);
  assert.equal(resolvedEffort(null, model({ reasoningEfforts: undefined }), 'Kimi'), null);
});

test('the picker Default option names what the harness reports, or says it does not', async () => {
  const { defaultEffortDescription } = await import('../src/effort-label.ts');
  assert.equal(defaultEffortDescription(model({ defaultReasoningEffort: 'high' })),
    "Use the harness's saved setting. The harness reports High.");
  assert.equal(defaultEffortDescription(model()),
    "Use the harness's saved setting. The harness does not report which level it uses.");
  assert.equal(defaultEffortDescription(model({ defaultReasoningEffort: 'default' })),
    "Use the harness's saved setting. The harness does not report which level it uses.");
  // A model with no effort dimension gets the plain sentence, never an Unknown claim.
  assert.equal(defaultEffortDescription(model({ reasoningEfforts: [] })), "Use the harness's saved setting.");
  assert.equal(defaultEffortDescription(undefined), "Use the harness's saved setting.");
});

test('an unknown level id falls back to the id itself', () => {
  assert.equal(resolvedEffort(null, model({ defaultReasoningEffort: 'xhigh' }), 'Codex')?.label, 'xhigh · Codex');
  assert.equal(resolvedEffort('xhigh', model({ defaultReasoningEffort: 'xhigh' }), 'Codex')?.label, 'xhigh · Explicit');
});
