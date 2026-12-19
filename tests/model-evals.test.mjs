import test from 'node:test';
import assert from 'node:assert/strict';
import { wilsonInterval } from '../evals/run.mjs';

test('Wilson 95% interval for 5 of 10', () => {
  const [low, high] = wilsonInterval(5, 10);
  assert.ok(Math.abs(low - 0.2366) < 0.0001);
  assert.ok(Math.abs(high - 0.7634) < 0.0001);
});

test('Wilson interval handles no trials and rejects invalid counts', () => {
  assert.deepEqual(wilsonInterval(0, 0), [0, 0]);
  assert.throws(() => wilsonInterval(2, 1), RangeError);
});
