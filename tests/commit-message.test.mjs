import test from 'node:test';
import assert from 'node:assert/strict';

const memory = new Map();
globalThis.localStorage = {
  getItem: key => memory.get(key) ?? null,
  setItem: (key, value) => memory.set(key, String(value)),
  removeItem: key => memory.delete(key),
};
const choice = await import('../src/commit-message.ts');

test('an unset choice leaves the default agent writing it', () => {
  memory.clear();
  assert.equal(choice.readChoice(), null);
  assert.equal(choice.includeUnstaged(), false);
});

test('a saved agent and model are remembered', () => {
  memory.clear();
  choice.writeChoice({ provider: 'codex', model: 'gpt-5' });
  assert.deepEqual(choice.readChoice(), { provider: 'codex', model: 'gpt-5' });
});

test('an agent without a one-shot mode is ignored', () => {
  memory.clear();
  memory.set('pandacode.commitMessage', JSON.stringify({ provider: 'kimi', model: 'k2' }));
  assert.equal(choice.readChoice(), null);
  assert.equal(choice.supportsCommitMessages('kimi'), false);
});

test('unreadable settings fall back to the default agent', () => {
  memory.clear();
  memory.set('pandacode.commitMessage', '{not json');
  assert.equal(choice.readChoice(), null);
});

test('the whole working tree is opt-in', () => {
  memory.clear();
  choice.setIncludeUnstaged(true);
  assert.equal(choice.includeUnstaged(), true);
  choice.setIncludeUnstaged(false);
  assert.equal(choice.includeUnstaged(), false);
});

test('every offered agent has a print mode', () => {
  for (const provider of choice.COMMIT_PROVIDERS) assert.equal(choice.supportsCommitMessages(provider), true);
  assert.ok(choice.COMMIT_PROVIDERS.includes('claude'));
  assert.ok(!choice.COMMIT_PROVIDERS.includes('hermes'));
});
