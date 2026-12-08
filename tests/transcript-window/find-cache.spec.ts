import { expect, test } from '@playwright/test';
import { agentTurns, settled } from '../transcript-fixtures';
import { transcriptOf, watchErrors, openThread, oversizedHistory, text } from '../helpers/transcript';

test.describe('transcript window', () => {
test('find counts and jumps to older matches evicted during the active query', async ({ page }) => {
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  // Exceed both Find's 2 MiB rendered-text budget and the 1 MiB HTML cache in seven expensive rows.
  const list = oversizedHistory(7, 360, '[Alpha][r]Beta and **zebra** crossing C#\n\n[r]: https://example.com/', 'AlphaBeta');
  await openThread(page, list);
  await expect(transcriptOf(page).getByText('Question 49', { exact: true })).toBeVisible();
  await settled(page);
  const oldest = transcriptOf(page).getByText('Question 0', { exact: true });
  await expect(transcriptOf(page).getByText('Question 6', { exact: true })).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+f');
  const find = page.getByRole('searchbox', { name: 'Find in thread' });
  const bar = page.locator('.thread-find'), count = page.locator('.thread-find-count');
  // Observe the batch landing before Find can draw the oldest turn and repopulate its HTML.
  await find.evaluate(async (input: HTMLInputElement, source) => {
    const { markdownCache } = await import('/src/dom.ts');
    const { findCounter } = await import('/src/transcript-host.ts');
    const counter = findCounter({ userHtml: () => '', version: () => 0 });
    input.addEventListener('find-refresh', () => {
      input.dataset.afterEviction = String(markdownCache.get(source) === undefined
        && counter.count({ role: 'assistant', content: source }, input.value) === 1);
    }, { capture: true, once: true });
  }, list[1].content);
  await find.fill('AlphaBeta');
  await expect(find).toHaveAttribute('data-after-eviction', 'true', { timeout: 30_000 });
  await expect(bar).toHaveAttribute('data-counted', 'AlphaBeta', { timeout: 30_000 });
  await expect(count).toHaveText('2 of 2');
  await find.press('Shift+Enter');
  await expect(count).toHaveText('1 of 2', { timeout: 65_000 });
  await expect(oldest).toBeInViewport({ timeout: 10_000 });
  await find.fill('zebra crossing C#');
  await expect(bar).toHaveAttribute('data-counted', 'zebra crossing C#', { timeout: 20_000 });
  await expect(count).toHaveText('1 of 1');
  expect(errors).toEqual([]);
});

test('find formats an evicted older reply again after a warm-up query', async ({ page }) => {
  test.slow();
  const errors = watchErrors(page);
  const list = oversizedHistory(18, 145, '[rare][ref] crossing\n\n[ref]: https://example.com/');
  await openThread(page, list);
  await expect(transcriptOf(page).getByText('Question 49', { exact: true })).toBeVisible();
  await settled(page);
  const oldest = transcriptOf(page).getByText('Question 0', { exact: true });
  await expect(oldest).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+f');
  const find = page.getByRole('searchbox', { name: 'Find in thread' });
  const bar = page.locator('.thread-find'), count = page.locator('.thread-find-count');
  await find.fill('no matching reply');
  await expect(bar).toHaveAttribute('data-counted', 'no matching reply', { timeout: 12_000 });
  await expect(count).toHaveText('No results');
  expect(await page.evaluate(async source => {
    const { markdownCache } = await import('/src/dom.ts');
    return markdownCache.get(source) === undefined;
  }, list[1].content)).toBe(true);
  await find.fill('rare crossing');
  await expect(bar).toHaveAttribute('data-counted', 'rare crossing', { timeout: 12_000 });
  await expect(count).toHaveText('1 of 1');
  expect(errors).toEqual([]);
});

test('find cancels the formatting batch on query change and close', async ({ page }) => {
  test.slow();
  const errors = watchErrors(page);
  await openThread(page, oversizedHistory(17, 9, 'Oversized history 0'));
  await expect(transcriptOf(page).getByText('Question 49', { exact: true })).toBeVisible();
  await settled(page);
  await expect(transcriptOf(page).getByText('Question 16', { exact: true })).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+f');
  const find = page.getByRole('searchbox', { name: 'Find in thread' });
  const phase = await find.evaluate((input: HTMLInputElement) => new Promise<string>(resolve => {
    const parse = JSON.parse;
    const parsed: number[] = [];
    let stage = 0;
    JSON.parse = (text, reviver) => {
      const result = parse(text, reviver);
      const turn = result?.type === 'Document' ? text.match(/Oversized history (\d+)/)?.[1] : undefined;
      if (turn === undefined) return result;
      parsed.push(Number(turn));
      if (stage++ < 2) {
        const first = stage === 1;
        // Retire this query between slices, with more replies still waiting.
        setTimeout(() => {
          if (first) {
            input.value = 'second absent query';
            input.dispatchEvent(new Event('input', { bubbles: true }));
          } else {
            input.closest('.thread-find')!.querySelector<HTMLButtonElement>('[data-find-close]')!.click();
            setTimeout(() => { JSON.parse = parse; resolve(parsed.join(',')); }, 200);
          }
        });
        const start = performance.now();
        while (performance.now() - start < 9) { /* Force the formatter to yield after this reply. */ }
      }
      return result;
    };
    input.value = 'first absent query';
    input.dispatchEvent(new Event('input', { bubbles: true }));
  }));
  expect(phase).toBe('0,1');
  await expect(find).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('find formatting clears its pending state on rejection and non-abort cancellation', async ({ page }) => {
  const errors = watchErrors(page);
  await page.goto('/');
  const result = await page.evaluate(async () => {
    const { mountTranscriptView } = await import('/src/transcript-view.ts');
    const { markdownCache } = await import('/src/dom.ts');
    const scroller = document.body.appendChild(document.createElement('div'));
    const row = scroller.appendChild(document.createElement('section'));
    const input = document.body.appendChild(document.createElement('input'));
    const rejectSource = 'Deferred **reject** needle reply ' + Math.random();
    const cancelSource = 'Deferred **cancel** other reply ' + Math.random();
    let currentOpen = 'session-a';
    let mode: 'reject' | 'cancel' | 'ok' = 'reject';
    let deferredSource = rejectSource;
    let paintCalls = 0;
    const reported: string[] = [];
    const tv = mountTranscriptView<{ id: string; content: string }, undefined>({
      scroller,
      openId: () => currentOpen,
      drawsWhole: () => false,
      elsewhere: () => false,
      visible: () => true,
      savedTurns: () => [],
      turnIds: turn => [turn.id],
      messagesOf: () => [],
      markup: () => () => '',
      captureViews: () => undefined,
      restoreViews: () => {},
      prepare: () => new Map(),
      redrawRow: r => r,
      rowsChanged: () => {},
      watch: () => ({ apply() {}, shift: 0 }),
      placed: () => {},
      trimBlocked: () => true,
      findInput: () => input,
      findCount: () => 0,
      prepareCounts: () => undefined,
      deferredReplies: () => deferredSource ? [{ role: 'assistant', content: deferredSource }] : [],
      paintDeferred: () => {
        paintCalls++;
        if (mode === 'reject') throw new Error('simulated paint failure');
        if (mode === 'cancel') currentOpen = 'session-b';
        else deferredSource = '';
      },
      fetchOlder: () => {},
      report: error => reported.push(error instanceof Error ? error.message : String(error)),
    });
    tv.view = { sessionId: 'session-a', first: 'm1', ids: [['m0'], ['m1']], turns: [{ id: 'm0', content: 'old' }, { id: 'm1', content: 'new' }], rows: [{ html: '', nodes: [row] }], trimmed: new Map() };
    const waitSettled = async (): Promise<boolean> => {
      for (let i = 0; i < 60 && !tv.countsSettled(); i++) await new Promise(resolve => setTimeout(resolve, 10));
      return tv.countsSettled();
    };
    try {
      // 1. Rejection during onFormatted must clear `formatting` in .finally (so a retry runs and settles),
      // while countsSettled() stays false as long as an unpainted matching deferred reply remains.
      tv.noteFind('session-a');
      input.value = 'needle';
      tv.showForFind('needle');
      for (let i = 0; i < 60 && !reported.length; i++) await new Promise(resolve => setTimeout(resolve, 10));
      await new Promise(resolve => setTimeout(resolve, 10));
      const settledWhileUnpaintedAfterReject = tv.countsSettled();
      const reportedAfterReject = [...reported];

      // A subsequent formatForFind for the same query must be able to run and succeed.
      mode = 'ok';
      tv.showForFind('needle');
      const settledAfterRetry = await waitSettled();
      const callsAfterRetry = paintCalls;

      // 2. Non-abort cancellation (openId mismatch without aborting signal) must also clear `formatting`
      // without prematurely settling while the cancelled matching reply is still unpainted.
      mode = 'cancel';
      deferredSource = cancelSource;
      input.value = 'other';
      tv.showForFind('other');
      for (let i = 0; i < 60 && currentOpen === 'session-a'; i++) await new Promise(resolve => setTimeout(resolve, 10));
      await new Promise(resolve => setTimeout(resolve, 30));
      currentOpen = 'session-a';
      const settledWhileUnpaintedAfterCancel = tv.countsSettled();
      mode = 'ok';
      tv.showForFind('other');
      const settledAfterCancelRetry = await waitSettled();
      const callsAfterCancelRetry = paintCalls;
      return {
        settledWhileUnpaintedAfterReject,
        reportedAfterReject,
        settledAfterRetry,
        callsAfterRetry,
        settledWhileUnpaintedAfterCancel,
        settledAfterCancelRetry,
        callsAfterCancelRetry,
      };
    } finally {
      tv.forgetFind();
      markdownCache.delete(rejectSource);
      markdownCache.delete(cancelSource);
      scroller.remove();
      input.remove();
    }
  });
  expect(result).toEqual({
    settledWhileUnpaintedAfterReject: false,
    reportedAfterReject: ['simulated paint failure'],
    settledAfterRetry: true,
    callsAfterRetry: 2,
    settledWhileUnpaintedAfterCancel: false,
    settledAfterCancelRetry: true,
    callsAfterCancelRetry: 4,
  });
  expect(errors).toEqual([]);
});

test('find cancels background tool-counting slices on abort signal and close', async ({ page }) => {
  const errors = watchErrors(page);
  await openThread(page, agentTurns(18));
  await expect(text(page, 'Result 017')).toHaveCount(1);
  await expect(text(page, 'Result 000')).toHaveCount(0);
  await settled(page);

  // Direct AbortSignal check on findCounter().prepare().
  const directDecoded = await page.evaluate(async () => {
    const { findCounter } = await import('/src/transcript-host.ts');
    const counter = findCounter({ userHtml: () => '', version: () => 0 });
    const turns = Array.from({ length: 12 }, (_, i) => ({
      key: `k${i}`,
      activity: Array.from({ length: 3 }, (_, j) => ({
        id: i * 10 + j, sessionId: 's', role: 'tool' as const, createdAt: 0,
        content: JSON.stringify({ type: 'tool_activity', version: 1, id: `direct-abort-${i}-${j}`, name: 'Read', status: 'completed', input: 'a.ts', output: 'hello' }),
      })),
      errors: [], notes: [],
    }));
    const controller = new AbortController();
    const parse = JSON.parse;
    let decoded = 0;
    JSON.parse = (text, reviver) => {
      const parsed = parse(text, reviver);
      if (parsed?.type === 'tool_activity' && String(parsed.id).startsWith('direct-abort-')) {
        decoded++;
        if (decoded === 1) {
          controller.abort();
          const start = performance.now();
          while (performance.now() - start < 9) { /* exceed slice budget */ }
        }
      }
      return parsed;
    };
    try {
      await counter.prepare(turns as any, controller.signal);
      await new Promise(resolve => setTimeout(resolve, 60));
      return decoded;
    } finally { JSON.parse = parse; }
  });
  expect(directDecoded).toBe(1);

  // End-to-end: closing the Find bar immediately stops the remaining tool-counting slices.
  await page.keyboard.press('ControlOrMeta+f');
  const find = page.getByRole('searchbox', { name: 'Find in thread' });
  const liveDecoded = await find.evaluate((input: HTMLInputElement) => new Promise<number>(resolve => {
    const parse = JSON.parse;
    let decoded = 0;
    JSON.parse = (text, reviver) => {
      const parsed = parse(text, reviver);
      if (parsed?.type === 'tool_activity' && /^t\d+$/.test(String(parsed.id)) && Number(String(parsed.id).slice(1)) < 36) {
        decoded++;
        if (decoded === 1) {
          setTimeout(() => {
            input.closest('.thread-find')?.querySelector<HTMLButtonElement>('[data-find-close]')?.click();
            setTimeout(() => { JSON.parse = parse; resolve(decoded); }, 150);
          });
          const start = performance.now();
          while (performance.now() - start < 9) { /* Force the 8ms tool-counting slice to yield after this tool. */ }
        }
      }
      return parsed;
    };
    input.value = 'absent tool query';
    input.dispatchEvent(new Event('input', { bubbles: true }));
  }));
  expect(liveDecoded).toBe(1);
  await expect(find).toHaveCount(0);
  expect(errors).toEqual([]);
});
});
