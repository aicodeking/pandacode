import test from 'node:test';
import assert from 'node:assert/strict';
import { leftPercent, resetForWindow } from '../src/usage-resets.ts';

const reset = (over = {}) => ({ window: '5 hours', available: 2, expiresAt: null, id: '1042', ...over });
const now = Date.parse('2026-12-07T12:00:00Z');
const later = new Date(now + 86_400_000).toISOString();
const earlier = new Date(now - 60_000).toISOString();

test('percent left is 100 minus used, clamped to the meter and given to one decimal', () => {
  assert.equal(leftPercent(22), 78);
  assert.equal(leftPercent(0), 100);
  assert.equal(leftPercent(100), 0);
  assert.equal(leftPercent(120), 0);
  assert.equal(leftPercent(-4), 100);
  assert.equal(leftPercent(64.4), 35.6);
  assert.equal(leftPercent(Number.NaN), 0);
});

test('a reset matches its window exactly, ignoring case', () => {
  assert.equal(resetForWindow([reset()], '5 hours')?.id, '1042');
  assert.equal(resetForWindow([reset({ window: 'WEEKLY' })], 'Weekly')?.id, '1042');
  assert.equal(resetForWindow([reset({ window: '5-hour' })], '5 hours')?.id, '1042');
});

test('a reset matches when the window label contains it (codex names)', () => {
  assert.equal(resetForWindow([reset({ window: 'Weekly' })], 'Codex · Weekly')?.id, '1042');
  assert.equal(resetForWindow([reset()], '5-hour window')?.id, '1042');
  assert.equal(resetForWindow([reset()], 'Go · 5 hours')?.id, '1042');
  // …and the other way round, for resets the native side names longer than the label.
  assert.equal(resetForWindow([reset({ window: '5-hour window' })], '5 hours')?.id, '1042');
});

test('windows without a matching banked reset match nothing', () => {
  assert.equal(resetForWindow(undefined, '5 hours'), null);
  assert.equal(resetForWindow([], '5 hours'), null);
  assert.equal(resetForWindow([reset({ available: 0 })], '5 hours'), null);
  assert.equal(resetForWindow([reset({ window: '7 days' })], '5 hours'), null);
  assert.equal(resetForWindow([reset({ window: '7 days' })], 'Weekly'), null);
  assert.equal(resetForWindow([reset()], ''), null);
  // The first match wins when several windows could claim a reset.
  assert.equal(resetForWindow([reset({ id: 'a' }), reset({ id: 'b', window: '5-hour window' })], '5 hours')?.id, 'a');
});

test('an already expired reset is not offered', () => {
  assert.equal(resetForWindow([reset({ expiresAt: earlier })], '5 hours', now), null);
  assert.equal(resetForWindow([reset({ expiresAt: later })], '5 hours', now)?.id, '1042');
  // An unreadable expiry trusts the backend's available count.
  assert.equal(resetForWindow([reset({ expiresAt: 'soon' })], '5 hours', now)?.id, '1042');
});
