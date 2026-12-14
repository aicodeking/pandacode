import test from 'node:test';
import assert from 'node:assert/strict';
import { canNestedScrollerConsume, decideScrollTransition, shouldWheelRestick } from '../../src/transcript-scroll.ts';
import { at, wheel, element, withComputedStyle, nested } from '../helpers/transcript-scroll.mjs';

test('a scroll of our own changes nothing but the last position', () => {
  assert.deepEqual(decideScrollTransition(at({ top: 300, programmatic: true })), { stickToBottom: true, resumeFollow: true, nextLastTop: 300, action: 'ignore' });
  assert.deepEqual(decideScrollTransition(at({ top: 300, stickToBottom: false, resumeFollow: false, programmatic: true })), { stickToBottom: false, resumeFollow: false, nextLastTop: 300, action: 'ignore' });
});

test('a programmatic scroll records the clamped position', () => {
  assert.equal(decideScrollTransition(at({ top: 900, programmatic: true })).nextLastTop, 600);
  assert.equal(decideScrollTransition(at({ top: -20, programmatic: true })).nextLastTop, 0);
});

test('a 1px nudge up from the bottom releases the follow instead of snapping back', () => {
  assert.deepEqual(decideScrollTransition(at({ top: 599 })), { stickToBottom: false, resumeFollow: true, nextLastTop: 599, action: 'release' });
});

test('a 2px nudge up from the bottom releases, even with resumeFollow set and within the restick gap', () => {
  const result = decideScrollTransition(at({ top: 598, stickToBottom: false, resumeFollow: true, lastTop: 600 }));
  assert.equal(result.action, 'release');
  assert.equal(result.stickToBottom, false);
  assert.equal(result.resumeFollow, true, 'moving up keeps resumeFollow, so coming back down follows again');
});

test('a 1px nudge up stays released while resting there, and re-sticks on the way back down', () => {
  const up = decideScrollTransition(at({ top: 599 }));
  assert.deepEqual(up, { stickToBottom: false, resumeFollow: true, nextLastTop: 599, action: 'release' });
  // Another scroll event at the same place (gap 1, within the restick gap) is not a move down.
  const resting = decideScrollTransition(at({ top: 599, lastTop: up.nextLastTop, stickToBottom: up.stickToBottom, resumeFollow: up.resumeFollow }));
  assert.deepEqual(resting, { stickToBottom: false, resumeFollow: true, nextLastTop: 599, action: 'keep' });
  const down = decideScrollTransition(at({ top: 600, lastTop: resting.nextLastTop, stickToBottom: resting.stickToBottom, resumeFollow: resting.resumeFollow }));
  assert.deepEqual(down, { stickToBottom: true, resumeFollow: true, nextLastTop: 600, action: 'restick' });
});

test('a move down to within the restick gap does not restick while resumeFollow is paused', () => {
  const result = decideScrollTransition(at({ top: 599, lastTop: 597, stickToBottom: false, resumeFollow: false }));
  assert.deepEqual(result, { stickToBottom: false, resumeFollow: false, nextLastTop: 599, action: 'keep' });
});

test('scrolling down by less than a rounding step near the bottom is not a return', () => {
  const result = decideScrollTransition(at({ top: 598.8, lastTop: 598.5, stickToBottom: false, resumeFollow: true }));
  assert.equal(result.action, 'keep');
  assert.equal(result.stickToBottom, false);
});

test('a scripted jump to the bottom after scrolling up re-sticks', () => {
  // The reader scrolled up (released, resumeFollow kept), then scrollTop = scrollHeight clamps to the end.
  const up = decideScrollTransition(at({ top: 200, lastTop: 600 }));
  assert.equal(up.action, 'release');
  const back = decideScrollTransition(at({ top: 1000, lastTop: up.nextLastTop, stickToBottom: up.stickToBottom, resumeFollow: up.resumeFollow }));
  assert.deepEqual(back, { stickToBottom: true, resumeFollow: true, nextLastTop: 600, action: 'restick' });
});

test('sub-pixel jitter at the bottom is not an upward scroll', () => {
  assert.equal(decideScrollTransition(at({ top: 599.7 })).action, 'keep');
  assert.equal(decideScrollTransition(at({ top: 599.7 })).stickToBottom, true);
});

test('elastic overscroll past the end clamps to the bottom and keeps following', () => {
  const result = decideScrollTransition(at({ top: 640 }));
  assert.deepEqual(result, { stickToBottom: true, resumeFollow: true, nextLastTop: 600, action: 'keep' });
});

test('elastic overscroll above the top clamps to 0', () => {
  const result = decideScrollTransition(at({ top: -35, lastTop: 0, stickToBottom: false, resumeFollow: false }));
  assert.deepEqual(result, { stickToBottom: false, resumeFollow: false, nextLastTop: 0, action: 'keep' });
});

test('the rubber band settling back from past the end is not a release', () => {
  // The last event reported 640 (clamped to 600 then); the band now settles at 600.
  assert.equal(decideScrollTransition(at({ top: 600, lastTop: 600 })).action, 'keep');
});

test('content shrinking under a follower re-pins rather than releasing', () => {
  // Content shrank from 1000 to 800: maxTop is now 400 while lastTop was 600.
  const result = decideScrollTransition(at({ top: 400, lastTop: 600, scrollHeight: 800 }));
  assert.deepEqual(result, { stickToBottom: true, resumeFollow: true, nextLastTop: 400, action: 'repin' });
});

test('WebKit shrinking content by half a pixel under a follower re-pins rather than releasing', () => {
  // scrollHeight 1000 -> 999.5: maxTop 599.5, and WebKit reports the clamped scrollTop rounded down to 599.
  const result = decideScrollTransition(at({ top: 599, lastTop: 600, scrollHeight: 999.5 }));
  assert.deepEqual(result, { stickToBottom: true, resumeFollow: true, nextLastTop: 599, action: 'repin' });
  // A whole pixel too.
  assert.equal(decideScrollTransition(at({ top: 599, lastTop: 600, scrollHeight: 999 })).action, 'repin');
  // Paused resumeFollow is carried through.
  assert.deepEqual(decideScrollTransition(at({ top: 599, lastTop: 600, scrollHeight: 999.5, resumeFollow: false })),
    { stickToBottom: true, resumeFollow: false, nextLastTop: 599, action: 'repin' });
});

test('content shrinking while the reader also moved well above the new end releases', () => {
  // maxTop drops to 500 but the reader is at 300: more than a clamp.
  const result = decideScrollTransition(at({ top: 300, lastTop: 600, scrollHeight: 900 }));
  assert.equal(result.action, 'release');
  assert.equal(result.stickToBottom, false);
});

test('a follower clamped by a reflow that grew back before the scroll event re-pins (recorded in WebKit)', () => {
  // Opening a 12-turn thread: pinned at 3620 of 4388 (maxTop 3620); the inspector's render laid the page out while the
  // transcript was momentarily shorter of room, WebKit clamped scrollTop to 3523, and the scroll event arrived with
  // scrollHeight 4430 (maxTop 3662), 139px short.
  const input = { top: 3523, lastTop: 3620, scrollHeight: 4430, clientHeight: 768, stickToBottom: true, resumeFollow: true, programmatic: false };
  assert.deepEqual(decideScrollTransition({ ...input, layoutChanged: true, userScrolling: false }),
    { stickToBottom: true, resumeFollow: true, nextLastTop: 3523, action: 'repin' });
  // The same move with the layout unchanged is the reader (a scrollbar drag, keys, a script): it releases.
  assert.equal(decideScrollTransition({ ...input, layoutChanged: false }).action, 'release');
  // So is one during a gesture of the reader's, whatever the layout did.
  assert.equal(decideScrollTransition({ ...input, layoutChanged: true, userScrolling: true }).action, 'release');
});

test('a follower clamped by a reflow that came back to the same extent re-pins when its surroundings changed (recorded in WebKit)', () => {
  // Back on a remembered page: pinned at 732 of 1500 in 768; the inspector redrew and WebKit clamped to 593 in a layout
  // between, and the scroll event arrived with the extent just as it was. Only the change around it tells it from a script.
  const input = { top: 593, lastTop: 732, scrollHeight: 1500, clientHeight: 768, stickToBottom: true, resumeFollow: true, programmatic: false };
  assert.equal(decideScrollTransition({ ...input, layoutChanged: true }).action, 'repin');
  assert.equal(decideScrollTransition({ ...input, layoutChanged: false }).action, 'release');
});

test('a layout change never re-pins a reader who already left, nor a move down', () => {
  assert.equal(decideScrollTransition(at({ top: 400, lastTop: 500, stickToBottom: false, layoutChanged: true })).action, 'release');
  assert.equal(decideScrollTransition(at({ top: 600, lastTop: 590, scrollHeight: 1000, layoutChanged: true })).action, 'keep');
});

test('a 1px nudge up from the bottom still releases while the layout holds still, even with a gesture noted', () => {
  assert.equal(decideScrollTransition(at({ top: 599, layoutChanged: false, userScrolling: false })).action, 'release');
  assert.equal(decideScrollTransition(at({ top: 599, layoutChanged: true, userScrolling: true })).action, 'release');
});

test('content shrinking while not following is an ordinary clamp, and may release', () => {
  const result = decideScrollTransition(at({ top: 400, lastTop: 600, scrollHeight: 800, stickToBottom: false, resumeFollow: false }));
  assert.equal(result.action, 'release');
  assert.equal(result.stickToBottom, false);
});

test('returning to the bottom resticks when resumeFollow is set', () => {
  const result = decideScrollTransition(at({ top: 599, lastTop: 500, stickToBottom: false, resumeFollow: true }));
  assert.deepEqual(result, { stickToBottom: true, resumeFollow: true, nextLastTop: 599, action: 'restick' });
});

test('returning to the bottom does not restick when resumeFollow is off', () => {
  const result = decideScrollTransition(at({ top: 600, lastTop: 500, stickToBottom: false, resumeFollow: false }));
  assert.deepEqual(result, { stickToBottom: false, resumeFollow: false, nextLastTop: 600, action: 'keep' });
});

test('scrolling down short of the bottom does not restick', () => {
  const result = decideScrollTransition(at({ top: 590, lastTop: 500, stickToBottom: false, resumeFollow: true }));
  assert.deepEqual(result, { stickToBottom: false, resumeFollow: true, nextLastTop: 590, action: 'keep' });
});

test('scrolling up far from the bottom releases and keeps resumeFollow as it was', () => {
  assert.deepEqual(decideScrollTransition(at({ top: 100, lastTop: 300, stickToBottom: false, resumeFollow: true })),
    { stickToBottom: false, resumeFollow: true, nextLastTop: 100, action: 'release' });
  assert.deepEqual(decideScrollTransition(at({ top: 100, lastTop: 300, stickToBottom: false, resumeFollow: false })),
    { stickToBottom: false, resumeFollow: false, nextLastTop: 100, action: 'release' });
});

test('content shorter than the viewport keeps a follower, and a released reader stays released without moving down', () => {
  const following = decideScrollTransition(at({ top: 0, lastTop: 0, scrollHeight: 300 }));
  assert.deepEqual(following, { stickToBottom: true, resumeFollow: true, nextLastTop: 0, action: 'keep' });
  const released = decideScrollTransition(at({ top: 0, lastTop: 0, scrollHeight: 300, stickToBottom: false, resumeFollow: true }));
  assert.deepEqual(released, { stickToBottom: false, resumeFollow: true, nextLastTop: 0, action: 'keep' });
});

test('a gesture of the reader\'s never re-pins: a move up during one always releases', () => {
  // A layout change noted mid-gesture (the old surroundings watch fired on the dock, the sky, the composer).
  assert.deepEqual(decideScrollTransition(at({ top: 500, layoutChanged: true, userScrolling: true })),
    { stickToBottom: false, resumeFollow: true, nextLastTop: 500, action: 'release' });
  // Content shrinking under the reader as they scroll up a pixel from the end: still the reader leaving.
  assert.deepEqual(decideScrollTransition(at({ top: 599, lastTop: 600, scrollHeight: 999.5, userScrolling: true })),
    { stickToBottom: false, resumeFollow: true, nextLastTop: 599, action: 'release' });
  assert.equal(decideScrollTransition(at({ top: 599, lastTop: 600, scrollHeight: 999, layoutChanged: true, userScrolling: true })).action, 'release');
  // The same shrink with no gesture is a clamp, and re-pins.
  assert.equal(decideScrollTransition(at({ top: 599, lastTop: 600, scrollHeight: 999.5, userScrolling: false })).action, 'repin');
});

test('no input combination with a gesture under way answers repin', () => {
  for (const top of [-20, 0, 300, 598, 599, 599.7, 600, 640]) {
    for (const lastTop of [0, 300, 599, 600, 640]) {
      for (const scrollHeight of [800, 999, 999.5, 1000, 1200]) {
        for (const layoutChanged of [false, true]) {
          const result = decideScrollTransition(at({ top, lastTop, scrollHeight, layoutChanged, userScrolling: true }));
          assert.notEqual(result.action, 'repin', JSON.stringify({ top, lastTop, scrollHeight, layoutChanged }));
        }
      }
    }
  }
});

test('an upward or zero wheel never resticks and resets the downward travel', () => {
  assert.deepEqual(shouldWheelRestick(wheel({ deltaY: -10, downAccum: 30 })), { restick: false, deliberate: false, nextDownAccum: 0 });
  assert.deepEqual(shouldWheelRestick(wheel({ deltaY: 0, downAccum: 30 })), { restick: false, deliberate: false, nextDownAccum: 0 });
});

test('tiny trackpad jitter right after an upward swipe does not restick, even at the end', () => {
  for (const deltaY of [0.01, 0.5, 2, 3]) {
    const result = shouldWheelRestick(wheel({ deltaY, now: 1050, lastUpwardWheelAt: 1000 }));
    assert.equal(result.restick, false, `+${deltaY}`);
    assert.equal(result.deliberate, false, `+${deltaY} must not arm resumeFollow either`);
  }
  // Several jitters adding up past the intent threshold inside the cooldown still do not.
  let downAccum = 0;
  for (let i = 0; i < 8; i++) {
    const result = shouldWheelRestick(wheel({ deltaY: 2, now: 1000 + i * 20, lastUpwardWheelAt: 1000, downAccum }));
    assert.equal(result.restick, false);
    downAccum = result.nextDownAccum;
  }
  assert.equal(downAccum, 16);
});

test('elastic overscroll past the end does not restick', () => {
  assert.equal(shouldWheelRestick(wheel({ gap: -15 })).restick, false);
  assert.equal(shouldWheelRestick(wheel({ gap: -15, deltaY: 120 })).restick, false);
  // Within half a pixel past the end is rounding, not a bounce.
  assert.equal(shouldWheelRestick(wheel({ gap: -0.4 })).restick, true);
});

test('a deliberate downward wheel at the end resticks', () => {
  // A big delta bypasses the cooldown (a fast scroll back down, or a scripted wheel right after one up).
  assert.deepEqual(shouldWheelRestick(wheel({ deltaY: 24, now: 1010, lastUpwardWheelAt: 1000 })), { restick: true, deliberate: true, nextDownAccum: 24 });
  // After the cooldown, accumulated travel of 12px is enough...
  assert.equal(shouldWheelRestick(wheel({ deltaY: 4, downAccum: 8, now: 1300, lastUpwardWheelAt: 1000 })).restick, true);
  // ...or a single 6px delta.
  assert.equal(shouldWheelRestick(wheel({ deltaY: 6, now: 1300, lastUpwardWheelAt: 1000 })).restick, true);
  // But a 3px delta alone after the cooldown is not yet intent.
  assert.equal(shouldWheelRestick(wheel({ deltaY: 3, now: 1300, lastUpwardWheelAt: 1000 })).restick, false);
  // Within the 2px restick gap counts as the end.
  assert.equal(shouldWheelRestick(wheel({ gap: 2 })).restick, true);
});

test('a deliberate wheel short of the end, or while already following, does not restick but is still deliberate', () => {
  assert.deepEqual(shouldWheelRestick(wheel({ gap: 2.5 })), { restick: false, deliberate: true, nextDownAccum: 40 });
  assert.deepEqual(shouldWheelRestick(wheel({ stickToBottom: true })), { restick: false, deliberate: true, nextDownAccum: 40 });
});

test('a nested scroller with room in the wheel direction consumes the wheel', () => withComputedStyle(() => {
  const { boundary, text } = nested({ scrollTop: 400 });
  assert.equal(canNestedScrollerConsume(text, boundary, 40), true);
  assert.equal(canNestedScrollerConsume(text, boundary, -40), true);
}));

test('a nested scroller at its top hands upward wheels to the transcript', () => withComputedStyle(() => {
  const { boundary, line } = nested({ scrollTop: 0 });
  assert.equal(canNestedScrollerConsume(line, boundary, -40), false);
  assert.equal(canNestedScrollerConsume(line, boundary, 40), true);
}));

test('a nested scroller at its bottom hands downward wheels to the transcript', () => withComputedStyle(() => {
  const { boundary, line } = nested({ scrollTop: 800 });
  assert.equal(canNestedScrollerConsume(line, boundary, 40), false);
  assert.equal(canNestedScrollerConsume(line, boundary, -40), true);
}));

test('an element that overflows but does not scroll (overflow visible or hidden) never consumes', () => withComputedStyle(() => {
  for (const overflowY of ['visible', 'hidden', 'clip']) {
    const { boundary, line } = nested({ overflowY, scrollTop: 400 });
    assert.equal(canNestedScrollerConsume(line, boundary, 40), false, overflowY);
  }
}));

test('scroll and overlay overflow count as scrolling', () => withComputedStyle(() => {
  for (const overflowY of ['scroll', 'overlay']) {
    const { boundary, line } = nested({ overflowY, scrollTop: 400 });
    assert.equal(canNestedScrollerConsume(line, boundary, 40), true, overflowY);
  }
}));

test('a scroller with no real overflow (within 1px) never consumes', () => withComputedStyle(() => {
  const { boundary, line } = nested({ scrollHeight: 201, clientHeight: 200, scrollTop: 0 });
  assert.equal(canNestedScrollerConsume(line, boundary, 40), false);
}));

test('the boundary itself is never counted', () => withComputedStyle(() => {
  const { boundary } = nested();
  assert.equal(canNestedScrollerConsume(boundary, boundary, 40), false);
}));

test('a nested scroller with no room lets an outer nested scroller consume', () => withComputedStyle(() => {
  const { boundary, block, line } = nested({ scrollTop: 400 });
  const inner = element({ parentNode: block, overflowY: 'auto', scrollHeight: 300, clientHeight: 100, scrollTop: 200 });
  line.parentNode = inner;
  assert.equal(canNestedScrollerConsume(line, boundary, 40), true);
}));

test('canNestedScrollerConsume is false without a target, a delta, or a DOM', () => {
  const { boundary, line } = nested({ scrollTop: 400 });
  withComputedStyle(() => {
    assert.equal(canNestedScrollerConsume(null, boundary, 40), false);
    assert.equal(canNestedScrollerConsume(line, boundary, 0), false);
  });
  assert.equal(typeof globalThis.getComputedStyle, 'undefined');
  assert.equal(canNestedScrollerConsume(line, boundary, 40), false);
});
