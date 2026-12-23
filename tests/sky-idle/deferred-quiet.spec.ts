import { expect, test, type Page } from '@playwright/test';
import { frames, instrumentSky, open, setIdleAfter } from '../helpers/sky-idle';

/** Timer cycles each test watches: enough to see the retry repeat, few enough to finish in about a second at rest. */
const CYCLES = 3;
/** Waits for the sky's next timer request, frame request or deferred draw (`on`), then sends `send`: a pointer move off
 * again at once (activity with no parting, so no vsync burst follows), or the reader's wheel over the transcript. `slow`
 * waits for a timer at the idle rate: until then the opened thread may still be growing, which drops pointer moves. */
type Step = { on: 'timers' | 'frames' | 'draws'; slow?: boolean; send?: 'pointer' | 'wheel' };

/** Runs `steps`, then returns how many frames the sky requested before each of its next `cycles` timer requests. Counting
 * starts and ends on a timer request, the same point of the timer → retry frame → timer cycle, so every entry is one whole
 * cycle whatever the wall clock does. */
const framesPerTimer = (page: Page, steps: Step[], cycles = CYCLES) => page.evaluate(({ steps, cycles }) => new Promise<number[]>(resolve => {
  const calls = (window as any).__skyCalls, waiting = [...steps], counts: number[] = [];
  let pending = 0;
  const send = (what: Step['send']): void => {
    const pane = document.querySelector<HTMLElement>('.main-pane')!, rect = pane.getBoundingClientRect();
    const at = { clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2, pointerType: 'mouse' };
    if (what === 'pointer') {
      pane.dispatchEvent(new PointerEvent('pointermove', { ...at, bubbles: true }));
      pane.dispatchEvent(new PointerEvent('pointerleave', at));
    } else if (what === 'wheel') document.querySelector('#transcript')!.dispatchEvent(new WheelEvent('wheel', { bubbles: true }));
  };
  const seen = (kind: Step['on']): void => {
    const step = waiting[0];
    if (step) {
      if (step.on !== kind || step.slow && !(window as any).__sky.slow) return;
      waiting.shift();
      // The count goes up just before the sky's own request: after a timer request, act once its task has stored the
      // timer; before a frame, act at the head of that same frame, ahead of the sky's callback.
      if (step.send && kind === 'timers') queueMicrotask(() => send(step.send));
      else if (step.send) requestAnimationFrame(() => send(step.send));
      return;
    }
    if (counts.length === cycles) return;
    if (kind === 'frames') pending++;
    if (kind !== 'timers') return;
    counts.push(pending);
    pending = 0;
    if (counts.length === cycles) resolve(counts);
  };
  for (const kind of ['timers', 'frames', 'draws'] as const) {
    let value = calls[kind] as number;
    Object.defineProperty(calls, kind, { configurable: true, enumerable: true, get: () => value, set(next: number) { value = next; seen(kind); } });
  }
}), { steps, cycles });

/** Every draw is deferred by the frame governor, counting the sky's in `__skyCalls.draws` (or painted again). */
const defer = (page: Page, on: boolean) => page.evaluate(async value => {
  const { defaultLoomGovernor: governor } = await import('/src/loom-governor.ts');
  (window as any).__skyCalls.draws ??= 0;
  const own = governor as unknown as { runFrame: unknown; __runFrame?: unknown };
  if (value) { own.__runFrame ??= own.runFrame; own.runFrame = () => { if (new Error().stack?.includes('/sky-window.ts')) (window as any).__skyCalls.draws++; return []; }; }
  else if (own.__runFrame) { own.runFrame = own.__runFrame; delete own.__runFrame; }
}, on);
async function openDeferred(page: Page): Promise<void> {
  await instrumentSky(page);
  await open(page);
  await setIdleAfter(page, 0);
  await defer(page, true);
}

// A sky whose draw the frame governor keeps deferring retries once on the next frame, then waits for its own timer:
// a rejected draw that re-armed requestAnimationFrame every time kept an idle window waking at display rate.
test('a sky whose draws keep being deferred retries once per timer tick, never every vsync', async ({ page }) => {
  await openDeferred(page);
  const painted = await frames(page);
  const retries = await framesPerTimer(page, [{ on: 'timers' }]);
  expect(retries, 'every timer cycle retries its deferred draw exactly once').toEqual([1, 1, 1]);
  expect(await frames(page), 'deferred draws paint nothing').toBe(painted);
  await defer(page, false);
  await expect.poll(() => frames(page), { timeout: 5_000 }).toBeGreaterThan(painted);
});

test('a pointer move after the retry is spent gets one new retry, then the sky returns to its timer', async ({ page }) => {
  await openDeferred(page);
  // The timer request that ends a deferred cycle: its retry is spent. The move cuts that wait short with a frame of its
  // own, whose deferred draw retries once.
  const requested = await framesPerTimer(page, [{ on: 'timers', slow: true, send: 'pointer' }]);
  expect(requested, 'the wake frame and its one retry, then one retry per timer').toEqual([2, 1, 1]);
});

test('a pointer move while the reader holds the retry frame resets the spent retry', async ({ page }) => {
  await openDeferred(page);
  // Move during the hold. Count from the resumed draw since the hold timer can fire early and be armed again.
  const retries = await framesPerTimer(page, [{ on: 'frames', send: 'wheel' }, { on: 'timers', send: 'pointer' }, { on: 'draws' }], 1);
  expect(retries, 'the resumed draw retries once').toEqual([1]);
});

test('wheel-only hold expiry restores one deferred retry', async ({ page }) => {
  await openDeferred(page);
  // Interrupt a queued retry and let the hold expire without a pointer wake.
  const retries = await framesPerTimer(page, [{ on: 'frames', send: 'wheel' }, { on: 'timers' }, { on: 'draws' }], 1);
  expect(retries).toEqual([1]);
});
