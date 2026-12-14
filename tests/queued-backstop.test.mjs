import test from 'node:test';
import assert from 'node:assert/strict';
import { QUEUED_BACKSTOP_MS, QueuedBackstop, readLatest } from '../src/queued-backstop.ts';

const queued = (createdAt, extra = {}) => ({ status: 'queued', createdAt, ...extra });
const running = (createdAt) => ({ status: 'running', createdAt });

/** A backstop on a fake clock: no sleeps, no real timers. */
function harness(thresholdMs = QUEUED_BACKSTOP_MS) {
  let now = 1_000_000;
  const backstop = new QueuedBackstop(() => now, thresholdMs);
  return { backstop, advance: (ms) => { now += ms; }, at: () => now };
}

test('the stale-queue threshold is 90 seconds', () => {
  assert.equal(QUEUED_BACKSTOP_MS, 90_000);
});

test('a queued row past the threshold refetches exactly once, then the fetched status renders', () => {
  const { backstop, advance, at } = harness();
  // The panel renders a row queued for 100 s already (an older snapshot than the open panel).
  let workers = [queued(at() - 100_000)];
  backstop.noteSnapshot(workers);
  // Nothing yet: the silence since this render is still fresh.
  assert.equal(backstop.due(workers), false);
  advance(90_000);
  // Stale row plus 90 s of silence: exactly one refetch.
  let refetches = 0;
  if (backstop.due(workers)) refetches += 1;
  assert.equal(refetches, 1);
  // No second refetch no matter how much longer the silence lasts.
  advance(600_000);
  if (backstop.due(workers)) refetches += 1;
  assert.equal(refetches, 1);
  // The refetch lands through the event path and paints a running row: disarmed, never refires.
  workers = [running(at() - 1_000)];
  backstop.noteSnapshot(workers);
  advance(600_000);
  assert.equal(backstop.due(workers), false);
});

test('no queued rows means no refetch and no timer', () => {
  const { backstop, advance } = harness();
  backstop.noteSnapshot([running(999_000)]);
  assert.equal(backstop.msUntilDue([running(999_000)]), null);
  advance(500_000);
  assert.equal(backstop.due([running(999_000)]), false);
  backstop.noteSnapshot([]);
  assert.equal(backstop.msUntilDue([]), null);
  advance(500_000);
  assert.equal(backstop.due([]), false);
});

test('a snapshot event before the threshold restarts the clock', () => {
  const { backstop, advance, at } = harness();
  const workers = [queued(at())];
  backstop.noteSnapshot(workers);
  advance(30_000);
  assert.equal(backstop.due(workers), false);
  // A real architect-event repaints the same queued row: the silence restarts.
  backstop.noteSnapshot(workers);
  advance(70_000);
  assert.equal(backstop.due(workers), false);
  // 90 s of silence after the last event, row queued 120 s: the backstop fires once.
  advance(20_000);
  assert.equal(backstop.due(workers), true);
  assert.equal(backstop.due(workers), false);
});

test('abandoned queued rows never arm the backstop', () => {
  const { backstop, advance, at } = harness();
  const workers = [queued(at() - 500_000, { abandoned: true })];
  backstop.noteSnapshot(workers);
  assert.equal(backstop.msUntilDue(workers), null);
  advance(500_000);
  assert.equal(backstop.due(workers), false);
});

test('the timer waits out the remaining silence, or the row age, whichever is longer', () => {
  const { backstop, advance, at } = harness();
  // Fresh row at paint: the full threshold of silence is still ahead.
  backstop.noteSnapshot([queued(at())]);
  assert.equal(backstop.msUntilDue([queued(at())]), QUEUED_BACKSTOP_MS);
  // 10 s of silence pass, then a repaint restarts the silence clock (a real event supersedes the backstop).
  advance(10_000);
  backstop.noteSnapshot([queued(at() - 200_000)]);
  assert.equal(backstop.msUntilDue([queued(at() - 200_000)]), QUEUED_BACKSTOP_MS);
  // Overdue on both counts: fire immediately.
  advance(QUEUED_BACKSTOP_MS);
  assert.equal(backstop.msUntilDue([queued(at() - 300_000)]), 0);
  assert.equal(backstop.due([queued(at() - 300_000)]), true);
});

test('nothing fires before any snapshot renders', () => {
  const { backstop } = harness();
  assert.equal(backstop.msUntilDue([queued(0)]), null);
  assert.equal(backstop.due([queued(0)]), false);
});

/** A read the test settles by hand. */
function deferred() {
  let resolve, reject;
  const promise = new Promise((ok, fail) => { resolve = ok; reject = fail; });
  return { promise, resolve, reject };
}

test('a refetch applies when nothing newer landed while it was in flight', async () => {
  const reads = new Map(), applied = [], pending = deferred();
  const done = readLatest(reads, 's', () => 'snapshot-1', () => pending.promise, team => applied.push(team));
  pending.resolve('fetched');
  await done;
  assert.deepEqual(applied, ['fetched']);
  assert.equal(reads.size, 0);
});

test('a slow refetch never rolls back a snapshot that arrived while it was in flight', async () => {
  let current = 'snapshot-1';
  const reads = new Map(), applied = [], pending = deferred();
  const done = readLatest(reads, 's', () => current, () => pending.promise, team => applied.push(team));
  current = 'snapshot-2';
  pending.resolve('stale');
  await done;
  assert.deepEqual(applied, []);
});

test('only the latest of overlapping refetches applies', async () => {
  const reads = new Map(), applied = [], first = deferred(), second = deferred();
  const one = readLatest(reads, 's', () => 'same', () => first.promise, team => applied.push(team));
  const two = readLatest(reads, 's', () => 'same', () => second.promise, team => applied.push(team));
  second.resolve('newer'); first.resolve('older');
  await Promise.all([one, two]);
  assert.deepEqual(applied, ['newer']);
  assert.equal(reads.size, 0);
});

test('a failed refetch is reported and applies nothing', async () => {
  const reads = new Map(), applied = [], failures = [], pending = deferred();
  const done = readLatest(reads, 's', () => 'same', () => pending.promise, team => applied.push(team), cause => failures.push(cause.message));
  pending.reject(new Error('offline'));
  await done;
  assert.deepEqual(applied, []);
  assert.deepEqual(failures, ['offline']);
  assert.equal(reads.size, 0);
});
