import test from 'node:test';
import assert from 'node:assert/strict';
import { captureTranscriptAnchor, onAnchorRestore, restoreScrollTop, scrollRemainder } from '../../src/transcript-scroll.ts';
import { fakeScroller, fakeTranscript, withLyingWebKit } from '../helpers/transcript-scroll.mjs';

test('restoreScrollTop carries only the rounding a webview dropped', () => {
  const scroller = fakeScroller({ round: true });
  restoreScrollTop(scroller, 100.4);
  assert.equal(scroller.scrollTop, 100);
  assert.ok(Math.abs(scrollRemainder(scroller) - 0.4) < 1e-9);
  // Something else scrolled since: the remainder no longer applies.
  scroller.scrollTop = 200;
  assert.equal(scrollRemainder(scroller), 0);
});

test('restoreScrollTop skips a write that would not move the scroller (it would end WKWebView momentum)', () => {
  let writes = 0, scrollTop = 300;
  const scroller = {
    scrollHeight: 10000, clientHeight: 500,
    get scrollTop() { return scrollTop; },
    set scrollTop(value) { writes++; scrollTop = Math.round(value); },
  };
  restoreScrollTop(scroller, 300);
  restoreScrollTop(scroller, 300.4);
  restoreScrollTop(scroller, 299.6);
  assert.equal(writes, 0);
  assert.equal(scroller.scrollTop, 300);
  // What was skipped is carried as the remainder, as a rounded write would have been.
  assert.ok(Math.abs(scrollRemainder(scroller) - -0.4) < 1e-9);
  restoreScrollTop(scroller, 300.5);
  assert.equal(writes, 1);
  restoreScrollTop(scroller, 310);
  assert.equal(writes, 2);
  assert.equal(scroller.scrollTop, 310);
});

test('restoreScrollTop never carries a clamp', () => {
  const scroller = fakeScroller({ round: true, scrollHeight: 1000, clientHeight: 500 });
  restoreScrollTop(scroller, 800);
  assert.equal(scroller.scrollTop, 500);
  assert.equal(scrollRemainder(scroller), 0);
});

/* onAnchorRestore */

test('onAnchorRestore hears every restore that moves the scroller, with the position it landed at', () => {
  const scroller = fakeScroller({ round: true, top: 300 }), heard = [];
  onAnchorRestore(scroller, top => heard.push(top));
  restoreScrollTop(scroller, 300.4);
  restoreScrollTop(scroller, 299.6);
  assert.deepEqual(heard, [], 'a write under half a pixel is skipped, so nothing is heard');
  restoreScrollTop(scroller, 1234.4);
  assert.deepEqual(heard, [1234], 'the actual (rounded) scrollTop, not the asked one');
  restoreScrollTop(scroller, 20000);
  assert.deepEqual(heard, [1234, 9500], 'a clamped write reports where it clamped to');
});

test('onAnchorRestore listeners are per scroller and all of them are called', () => {
  const one = fakeScroller(), two = fakeScroller(), heard = [];
  onAnchorRestore(one, top => heard.push(['a', top]));
  onAnchorRestore(one, top => heard.push(['b', top]));
  restoreScrollTop(two, 400);
  assert.deepEqual(heard, []);
  restoreScrollTop(one, 400);
  assert.deepEqual(heard, [['a', 400], ['b', 400]]);
});

test('captureTranscriptAnchor keeps the read row in place when rows land above it, though CSS.supports claims overflow-anchor', () => {
  withLyingWebKit(() => {
    const transcript = fakeTranscript(Array(10).fill(500), 2600);
    const restore = captureTranscriptAnchor(transcript);
    // Three older turns land above, each with a long reply that is clamped before the restore reads the layout.
    transcript.rows.unshift(transcript.rowOf('old0', 5000), transcript.rowOf('old1', 5000), transcript.rowOf('old2', 5000));
    transcript.rows.slice(0, 3).forEach(row => { row.height = 800; });
    restore();
    assert.equal(transcript.scrollTop, 2600 + 3 * 800);
    assert.equal(transcript.querySelector('[data-message-id="m5"]').getBoundingClientRect().top, -100);
  });
});

test('captureTranscriptAnchor counts what is still to come above the reader, however the engine reports overflow-anchor', () => {
  withLyingWebKit(() => {
    // No row in the band (an empty transcript region): the fallback is the change in extent plus `pending`.
    const transcript = fakeTranscript([], 0);
    let height = 4000;
    Object.defineProperty(transcript, 'scrollHeight', { get: () => height });
    transcript.scrollTop = 1000;
    const restore = captureTranscriptAnchor(transcript);
    height = 7000;
    restore(-2000);
    assert.equal(transcript.scrollTop, 1000 + 3000 - 2000, 'a negative pending (replies about to clamp) is never dropped');
  });
});
