import test from 'node:test';
import assert from 'node:assert/strict';

const { canOverrideModel } = await import('../src/architect-types.ts');
const queued = { status: 'queued', attempt: 1 };

test('only queued, non-abandoned workers can change model', () => {
  assert.equal(canOverrideModel(queued), true);
  assert.equal(canOverrideModel({ ...queued, abandoned: false }), true);
  assert.equal(canOverrideModel({ ...queued, abandoned: true }), false);
  for (const status of ['running', 'waiting', 'completed', 'failed', 'stopped', 'parked']) {
    assert.equal(canOverrideModel({ ...queued, status }), false, status);
  }
});

test('workers queued again after a launch keep their selected model', () => {
  for (const previousRun of [{ attempt: 2 }, { startedAt: 1 }, { wroteAt: 1 }, { resultRevision: 1 },
    { effortRetried: true }, { failovers: 1 }, { council: { startedAt: 1 } }]) {
    assert.equal(canOverrideModel({ ...queued, ...previousRun }), false, JSON.stringify(previousRun));
  }
});
