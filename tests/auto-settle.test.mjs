import test from 'node:test';
import assert from 'node:assert/strict';

const policy = await import('../src/auto-settle.ts');

test('preferences default off, persist independently, and require literal true', () => {
  const memory = new Map();
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: key => memory.get(key) ?? null,
    setItem: (key, value) => memory.set(key, String(value)),
  } });
  try {
    assert.equal(policy.AUTO_SETTLE_KEY, 'pandacode.autoSettleMerged');
    assert.equal(policy.AUTO_SETTLE_REMOVE_KEY, 'pandacode.autoSettleRemoveWorktree');
    assert.equal(policy.autoSettleEnabled(), false);
    assert.equal(policy.autoSettleRemoveEnabled(), false);
    policy.setAutoSettleEnabled(true);
    assert.equal(policy.autoSettleEnabled(), true);
    assert.equal(policy.autoSettleRemoveEnabled(), false);
    policy.setAutoSettleRemoveEnabled(true);
    policy.setAutoSettleEnabled(false);
    assert.equal(policy.autoSettleEnabled(), false);
    assert.equal(policy.autoSettleRemoveEnabled(), true);
    policy.setAutoSettleRemoveEnabled(false);
    assert.equal(policy.autoSettleRemoveEnabled(), false);
    for (const value of ['false', '1', 'TRUE', '']) {
      memory.set(policy.AUTO_SETTLE_KEY, value);
      memory.set(policy.AUTO_SETTLE_REMOVE_KEY, value);
      assert.equal(policy.autoSettleEnabled(), false);
      assert.equal(policy.autoSettleRemoveEnabled(), false);
    }
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original);
    else delete globalThis.localStorage;
  }
});

test('unavailable storage keeps both preferences off and setters harmless', () => {
  const original = Object.getOwnPropertyDescriptor(globalThis, 'localStorage');
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, get() { throw new Error('Unavailable'); } });
  try {
    assert.equal(policy.autoSettleEnabled(), false);
    assert.equal(policy.autoSettleRemoveEnabled(), false);
    assert.doesNotThrow(() => policy.setAutoSettleEnabled(true));
    assert.doesNotThrow(() => policy.setAutoSettleRemoveEnabled(true));
  } finally {
    if (original) Object.defineProperty(globalThis, 'localStorage', original);
    else delete globalThis.localStorage;
  }
});

test('only an observed nonempty state transitioning to merged qualifies', () => {
  for (const prev of [undefined, null, '', 'open', 'draft', 'closed', 'merged']) {
    for (const next of [undefined, null, '', 'open', 'draft', 'closed', 'merged']) {
      const expected = ['open', 'draft', 'closed'].includes(prev) && next === 'merged';
      assert.equal(policy.mergedTransition(prev, next), expected, `${prev} -> ${next}`);
      for (const enabled of [false, true]) {
        for (const stage of ['active', 'planned', 'completed']) {
          assert.equal(policy.shouldAutoSettle({ enabled, stage, prevPullState: prev, nextPullState: next }),
            enabled && stage !== 'completed' && expected);
        }
      }
    }
  }
  assert.equal(policy.shouldAutoSettle({ enabled: true, stage: 'active' }), false);
});

test('removal requires opt-in, an existing clean merged checkout, and published commits', () => {
  for (const removeEnabled of [false, true]) {
    for (const exists of [false, true]) {
      for (const clean of [false, true]) {
        for (const merged of [false, true]) {
          for (const hasUpstream of [undefined, false, true]) {
            for (const ahead of [undefined, 0, 1, 5]) {
              const input = { removeEnabled, exists, clean, merged, hasUpstream, ahead };
              assert.equal(policy.shouldRemoveWorktree(input),
                removeEnabled && exists && clean && merged && hasUpstream === true && (ahead === undefined || ahead === 0),
                JSON.stringify(input));
            }
          }
        }
      }
    }
  }
});
