import test from 'node:test';
import assert from 'node:assert/strict';
import { createSmoothScroller } from '../../src/transcript-scroll.ts';
import { fakeScroller, animationHarness, recorder } from '../helpers/transcript-scroll.mjs';

test('an instant scroll lands in one step without an animation frame', t => {
  const harness = animationHarness(t), scroller = fakeScroller(), log = recorder();
  const smooth = createSmoothScroller(scroller, log.options);
  smooth.scrollTo(800, { instant: true, onDone: log.onDone });
  assert.equal(scroller.scrollTop, 800);
  assert.deepEqual(log.steps, [800]);
  assert.deepEqual(log.done, [true]);
  assert.deepEqual(log.active, []);
  assert.equal(harness.pending(), 0);
  assert.equal(smooth.isActive(), false);
});

test('reduced motion scrolls instantly', t => {
  const harness = animationHarness(t, { reduced: true }), scroller = fakeScroller(), log = recorder();
  createSmoothScroller(scroller, log.options).scrollTo(800, { onDone: log.onDone });
  assert.equal(scroller.scrollTop, 800);
  assert.deepEqual(log.done, [true]);
  assert.equal(harness.pending(), 0);
});

test('a target within a pixel lands instantly', t => {
  const harness = animationHarness(t), scroller = fakeScroller({ top: 500 }), log = recorder();
  createSmoothScroller(scroller, log.options).scrollTo(500.8, { onDone: log.onDone });
  assert.equal(scroller.scrollTop, 500.8);
  assert.deepEqual(log.done, [true]);
  assert.equal(harness.pending(), 0);
});

test('a smooth scroll eases out monotonically and lands exactly within 280ms', t => {
  const harness = animationHarness(t), scroller = fakeScroller(), log = recorder();
  const smooth = createSmoothScroller(scroller, log.options);
  smooth.scrollTo(900, { onDone: log.onDone });
  assert.equal(smooth.isActive(), true);
  assert.deepEqual(log.active, [true]);
  assert.equal(scroller.scrollTop, 0, 'nothing moves before the first frame');
  const frames = harness.run(16);
  assert.ok(frames * 16 >= 200 && frames * 16 <= 280 + 16, `took ${frames} frames`);
  assert.equal(scroller.scrollTop, 900);
  assert.deepEqual(log.done, [true]);
  assert.deepEqual(log.active, [true, false]);
  assert.equal(smooth.isActive(), false);
  for (let index = 1; index < log.steps.length; index++) assert.ok(log.steps[index] >= log.steps[index - 1]);
  // Ease-out: the first half of the time covers well over half the distance.
  const half = log.steps[Math.floor(log.steps.length / 2) - 1];
  assert.ok(half > 450, `halfway at ${half}`);
  assert.equal(log.steps.at(-1), 900);
});

test('a short smooth scroll takes the minimum duration, a longer one a little longer', t => {
  const harness = animationHarness(t);
  const short = fakeScroller(), long = fakeScroller();
  createSmoothScroller(short).scrollTo(100);
  const shortFrames = harness.run(10);
  createSmoothScroller(long).scrollTo(1000);
  const longFrames = harness.run(10);
  assert.ok(shortFrames >= 20 && shortFrames <= 21, `short took ${shortFrames}`);
  assert.ok(longFrames > shortFrames && longFrames <= 28, `long took ${longFrames}`);
});

test('a distant target is bridged at once, then eased for the final approach', t => {
  const harness = animationHarness(t), scroller = fakeScroller({ scrollHeight: 50000, clientHeight: 500 }), log = recorder();
  createSmoothScroller(scroller, log.options).scrollTo(20000, { onDone: log.onDone });
  // Bridge to max(500 * 1.1, 600) = 600 short of the target.
  assert.equal(scroller.scrollTop, 19400);
  assert.deepEqual(log.steps, [19400]);
  const frames = harness.run(10);
  assert.ok(frames >= 22 && frames <= 23, `approach took ${frames} frames`);
  assert.equal(scroller.scrollTop, 20000);
  assert.deepEqual(log.done, [true]);
});

test('a distant target upward is bridged from below it', t => {
  const harness = animationHarness(t), scroller = fakeScroller({ scrollHeight: 50000, clientHeight: 1000, top: 30000 });
  createSmoothScroller(scroller).scrollTo(1000);
  // Bridge distance max(1000 * 1.1, 600) = 1100, and the jump threshold max(2200, 1200) is exceeded.
  assert.equal(scroller.scrollTop, 2100);
  harness.run();
  assert.equal(scroller.scrollTop, 1000);
});

test('a target just under the bridge threshold is not bridged', t => {
  const harness = animationHarness(t), scroller = fakeScroller({ scrollHeight: 50000, clientHeight: 500 });
  createSmoothScroller(scroller).scrollTo(1200);
  assert.equal(scroller.scrollTop, 0);
  harness.run();
  assert.equal(scroller.scrollTop, 1200);
});

test('a reader scrolling during the animation cancels it', t => {
  const harness = animationHarness(t), scroller = fakeScroller(), log = recorder();
  const smooth = createSmoothScroller(scroller, log.options);
  smooth.scrollTo(900, { onDone: log.onDone });
  harness.frame(); harness.frame();
  const reached = scroller.scrollTop;
  scroller.scrollTop = reached - 40; // the reader's wheel
  harness.frame();
  assert.equal(scroller.scrollTop, reached - 40, 'the animation leaves the reader where they scrolled');
  assert.deepEqual(log.done, [false]);
  assert.deepEqual(log.active, [true, false]);
  assert.equal(smooth.isActive(), false);
  assert.equal(harness.pending(), 0);
});

test('a small drift (within 3px) does not cancel', t => {
  const harness = animationHarness(t), scroller = fakeScroller(), log = recorder();
  createSmoothScroller(scroller, log.options).scrollTo(900, { onDone: log.onDone });
  harness.frame(); harness.frame();
  scroller.scrollTop += 2.5;
  harness.run();
  assert.equal(scroller.scrollTop, 900);
  assert.deepEqual(log.done, [true]);
});

test('content shrinking under the animation is a clamp, not the reader', t => {
  const harness = animationHarness(t), scroller = fakeScroller({ scrollHeight: 2000, clientHeight: 500 }), log = recorder();
  createSmoothScroller(scroller, log.options).scrollTo(1500, { onDone: log.onDone });
  harness.frame(100);
  assert.ok(scroller.scrollTop > 1000);
  // Content shrinks: maxTop is now 900, and the engine clamps scrollTop.
  scroller.scrollHeight = 1400;
  scroller.scrollTop = scroller.scrollTop;
  harness.run();
  assert.equal(scroller.scrollTop, 900);
  assert.deepEqual(log.done, [true]);
});

test('scroll anchoring moving scrollTop with a layout change mid-jump carries the animation along', t => {
  const harness = animationHarness(t), scroller = fakeScroller({ scrollHeight: 50000, clientHeight: 500 }), log = recorder();
  // A row's top, which moves when far rows above it lay out: the target follows it, as a jump's does.
  let rowTop = 20000;
  createSmoothScroller(scroller, log.options).scrollTo(() => rowTop, { onDone: log.onDone });
  assert.equal(scroller.scrollTop, 19400, 'bridged');
  harness.frame(); harness.frame();
  const before = scroller.scrollTop;
  // Far rows above clamp under Read more: the content above shrinks by 180px, and Chromium's overflow-anchor moves
  // scrollTop by the same amount so the reader's line stays put.
  scroller.scrollHeight -= 180;
  scroller.scrollTop = before - 180;
  rowTop -= 180;
  harness.frame();
  assert.ok(scroller.scrollTop >= before - 180, `continued from the anchored position (at ${scroller.scrollTop})`);
  harness.run();
  assert.equal(scroller.scrollTop, 19820);
  assert.deepEqual(log.done, [true]);
  // After the shift, every step still moves toward the target.
  const after = log.steps.slice(log.steps.indexOf(before) + 1);
  for (let index = 1; index < after.length; index++) assert.ok(after[index] >= after[index - 1], `step ${index}: ${after[index - 1]} -> ${after[index]}`);
});

test('a layout change that grows content above mid-jump is carried too', t => {
  const harness = animationHarness(t), scroller = fakeScroller({ scrollHeight: 5000, clientHeight: 500 }), log = recorder();
  let rowTop = 900;
  createSmoothScroller(scroller, log.options).scrollTo(() => rowTop, { onDone: log.onDone });
  harness.frame(); harness.frame();
  scroller.scrollHeight += 68;
  scroller.scrollTop += 68;
  rowTop += 68;
  harness.run();
  assert.equal(scroller.scrollTop, 968);
  assert.deepEqual(log.done, [true]);
});

test('an external scroll with no change in scrollHeight still cancels a jump', t => {
  const harness = animationHarness(t), scroller = fakeScroller({ scrollHeight: 50000, clientHeight: 500 }), log = recorder();
  createSmoothScroller(scroller, log.options).scrollTo(20000, { onDone: log.onDone });
  harness.frame(); harness.frame();
  const reached = scroller.scrollTop;
  scroller.scrollTop = reached - 180;
  harness.frame();
  assert.equal(scroller.scrollTop, reached - 180);
  assert.deepEqual(log.done, [false]);
  assert.deepEqual(log.active, [true, false]);
  assert.equal(harness.pending(), 0);
});

test('a webview rounding scrollTop to whole pixels never trips the drift check', t => {
  const harness = animationHarness(t), scroller = fakeScroller({ round: true }), log = recorder();
  createSmoothScroller(scroller, log.options).scrollTo(737, { onDone: log.onDone });
  harness.run(7);
  assert.equal(scroller.scrollTop, 737);
  assert.deepEqual(log.done, [true]);
  for (const top of log.steps) assert.equal(top, Math.round(top));
});

test('cancel() stops the animation and reports it did not land', t => {
  const harness = animationHarness(t), scroller = fakeScroller(), log = recorder();
  const smooth = createSmoothScroller(scroller, log.options);
  smooth.scrollTo(900, { onDone: log.onDone });
  harness.frame();
  smooth.cancel();
  assert.deepEqual(log.done, [false]);
  assert.deepEqual(log.active, [true, false]);
  assert.equal(harness.pending(), 0);
  smooth.cancel();
  assert.deepEqual(log.done, [false], 'a second cancel reports nothing');
  assert.deepEqual(log.active, [true, false]);
});

test('a function target is asked every frame and followed as it moves', t => {
  const harness = animationHarness(t), scroller = fakeScroller(), log = recorder();
  let goal = 500;
  createSmoothScroller(scroller, log.options).scrollTo(() => goal, { onDone: log.onDone });
  harness.frame(); harness.frame();
  goal = 1200;
  harness.run();
  assert.equal(scroller.scrollTop, 1200);
  assert.deepEqual(log.done, [true]);
});

test('a function target answering null abandons the scroll', t => {
  const harness = animationHarness(t), scroller = fakeScroller(), log = recorder();
  let goal = 800;
  createSmoothScroller(scroller, log.options).scrollTo(() => goal, { onDone: log.onDone });
  harness.frame();
  goal = null;
  harness.frame();
  assert.deepEqual(log.done, [false]);
  assert.deepEqual(log.active, [true, false]);
  assert.equal(harness.pending(), 0);
});

test('a null target from the start never animates', t => {
  const harness = animationHarness(t), scroller = fakeScroller(), log = recorder();
  createSmoothScroller(scroller, log.options).scrollTo(() => null, { onDone: log.onDone });
  assert.deepEqual(log.done, [false]);
  assert.deepEqual(log.active, []);
  assert.equal(harness.pending(), 0);
});

test('a new scroll supersedes the one in flight without flickering the active state', t => {
  const harness = animationHarness(t), scroller = fakeScroller(), log = recorder();
  const smooth = createSmoothScroller(scroller, log.options);
  const first = [], second = [];
  smooth.scrollTo(900, { onDone: landed => first.push(landed) });
  harness.frame(); harness.frame();
  smooth.scrollTo(300, { onDone: landed => second.push(landed) });
  assert.deepEqual(first, [false]);
  assert.deepEqual(log.active, [true]);
  harness.run();
  assert.equal(scroller.scrollTop, 300);
  assert.deepEqual(second, [true]);
  assert.deepEqual(log.active, [true, false]);
});

test('an instant scroll while one is in flight ends it', t => {
  const harness = animationHarness(t), scroller = fakeScroller(), log = recorder();
  const smooth = createSmoothScroller(scroller, log.options);
  const first = [];
  smooth.scrollTo(900, { onDone: landed => first.push(landed) });
  harness.frame();
  smooth.scrollTo(100, { instant: true, onDone: log.onDone });
  assert.equal(scroller.scrollTop, 100);
  assert.deepEqual(first, [false]);
  assert.deepEqual(log.done, [true]);
  assert.deepEqual(log.active, [true, false]);
  assert.equal(harness.pending(), 0);
});

test('a target past the end is clamped to the bottom', t => {
  const harness = animationHarness(t), scroller = fakeScroller({ scrollHeight: 1500, clientHeight: 500 }), log = recorder();
  createSmoothScroller(scroller, log.options).scrollTo(5000, { onDone: log.onDone });
  harness.run();
  assert.equal(scroller.scrollTop, 1000);
  assert.deepEqual(log.done, [true]);
});
