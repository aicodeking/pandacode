import { expect, test } from '@playwright/test';
import { exposePreviewMessages, pairs, say, settled } from '../transcript-fixtures';
import { OLDEST_DRAWN, OLDEST_LOADED, transcriptOf, message, watchErrors, seed, row, scrollUntilDrawn, drawnNumbers, loading } from '../helpers/transcript';

test.describe('transcript window', () => {
test('a left thread\'s rows are let go after the keep delay', async ({ page }) => {
  await page.goto('/');
  const result = await page.evaluate(async () => {
    const { leftRowsCache, LEFT_ROWS_KEEP_MS } = await import('/src/transcript-view.ts');
    const cache = leftRowsCache<never>(2, 120, 40);
    const row = () => ({ html: '', nodes: [document.createElement('section')] });
    const entry = () => ({ rows: [row()], trimmed: new Map<string, never>(), keys: ['1'] });
    const early = entry();
    cache.keep('early', early);
    const takenAtOnce = cache.take('early') === early;
    const late = entry();
    cache.keep('late', late);
    // The last thread left is the switch-back target: it waits however long the reader stays.
    await new Promise(resolve => setTimeout(resolve, 120));
    const lastHeld = cache.holds(late.rows[0].nodes[0]);
    // Another thread left: `late` is no longer the last, so its expiry starts now.
    const newest = entry();
    cache.keep('newest', newest);
    const heldBefore = cache.holds(late.rows[0].nodes[0]);
    await new Promise(resolve => setTimeout(resolve, 120));
    const heldAfter = cache.holds(late.rows[0].nodes[0]);
    const newestHeld = cache.holds(newest.rows[0].nodes[0]);
    // Kept again after a take: the earlier expiry does not cut the new keep short.
    const again = entry();
    cache.keep('again', again);
    cache.take('again');
    cache.keep('again', again);
    return { takenAtOnce, lastHeld, heldBefore, heldAfter, newestHeld, expired: cache.take('late'), keepMs: LEFT_ROWS_KEEP_MS, againHeld: cache.holds(again.rows[0].nodes[0]) };
  });
  expect(result).toEqual({ takenAtOnce: true, lastHeld: true, heldBefore: true, heldAfter: false, newestHeld: true, expired: undefined, keepMs: 20_000, againHeld: true });
});

test('a large tool record is described once and kept by digest, not by its strings', async ({ page }) => {
  await page.goto('/');
  const result = await page.evaluate(async () => {
    const { describeTool } = await import('/src/tool-trace.ts');
    // Above TRACE_ENTRY_CHARS (128K): each draw describes several such records, so a single kept slot would thrash.
    const big = (path: string, fill: string) => ({ name: 'Read', status: 'completed', input: JSON.stringify({ file_path: path }), output: `${fill}\n`.repeat(70_000) });
    const records = [big('/p/a.ts', 'a'), big('/p/b.ts', 'b'), big('/p/c.ts', 'c')];
    const first = records.map(describeTool);
    // Fresh copies of the same records (a thread's page read again) come back from the cache.
    const copies = records.map(record => ({ ...record, input: `${record.input} `.trim(), output: `${record.output}.`.slice(0, -1) }));
    const second = copies.map(describeTool);
    // A record that differs in one character is described afresh.
    const edited = { ...records[0], output: `${records[0].output.slice(0, -2)}z\n` };
    return {
      cached: second.every((trace, index) => trace === first[index]),
      frozen: first.every(Object.isFrozen),
      distinct: describeTool(edited) !== first[0],
      verbs: first.map(trace => trace.verb),
    };
  });
  expect(result.cached).toBe(true);
  expect(result.frozen).toBe(true);
  expect(result.distinct).toBe(true);
  expect(result.verbs.every(Boolean)).toBe(true);
});

test('discarded rows immediately release their lazy Markdown observer targets and source entries', async ({ page }) => {
  await page.goto('/');
  const counts = await page.evaluate(async () => {
    const { lazyMarkdown, trimWindow } = await import('/src/transcript-window.ts');
    const { leftRowsCache } = await import('/src/transcript-view.ts');
    const observed = new Set<Element>(), NativeObserver = window.IntersectionObserver;
    window.IntersectionObserver = class extends NativeObserver {
      observe(target: Element): void { observed.add(target); }
      unobserve(target: Element): void { observed.delete(target); }
    };
    try {
      const scroller = document.body.appendChild(document.createElement('div'));
      const cache = leftRowsCache(2, 3);
      const lazy = lazyMarkdown(scroller, () => {}, target => cache.holds(target));
      const connected = Object.getOwnPropertyDescriptor(Node.prototype, 'isConnected')!.get!;
      const sources: string[] = [];
      let inspected = 0;
      const thread = (size: number) => ({
        rows: Array.from({ length: size }, () => {
          const root = scroller.appendChild(document.createElement('section'));
          const reply = root.appendChild(document.createElement('div'));
          const source = `Reply ${sources.length}`;
          sources.push(source);
          Object.defineProperty(reply, 'isConnected', { get() { inspected++; return connected.call(reply); } });
          lazy.defer(reply, () => {}, source);
          return { html: '', nodes: [root] };
        }),
        trimmed: new Map(), keys: [],
      });
      const detach = (entry: ReturnType<typeof thread>) => entry.rows.forEach(row => row.nodes[0].remove());
      const older = thread(2);
      cache.keep('older', older);
      detach(older);
      const kept = observed.size;
      const oversized = thread(4);
      cache.keep('oversized', oversized);
      const stillShown = observed.size;
      detach(oversized);
      // The app offers rows to the cache before detaching them. They can stay on screen while a thread loads.
      await Promise.resolve();
      const skipped = observed.size;
      const detachedOversized = thread(4);
      detach(detachedOversized);
      cache.keep('detachedOversized', detachedOversized);
      const skippedDetached = observed.size;
      // Exceed the shared row budget, then reattach and trim the newest entry.
      const latest = thread(3);
      cache.keep('latest', latest);
      detach(latest);
      const evicted = observed.size;
      const restored = cache.take('latest')!;
      scroller.append(...restored.rows.flatMap(row => row.nodes));
      const reattached = lazy.pending().length;
      const tail = { html: '', nodes: [scroller.appendChild(document.createElement('section'))] };
      trimWindow({ ...restored, sessionId: 'latest', first: null, rows: [...restored.rows, tail], turns: [], ids: [['0'], ['1'], ['2'], ['3']] }, 3, () => undefined);
      const before = inspected;
      for (const source of sources) lazy.flushSource(source);
      // Read the observer before pending(): pending already prunes disconnected targets.
      return { kept, stillShown, skipped, skippedDetached, evicted, reattached, trimmed: observed.size, pending: lazy.pending().length, discardedInspections: inspected - before };
    } finally { window.IntersectionObserver = NativeObserver; }
  });
  expect(counts).toEqual({ kept: 2, stillShown: 6, skipped: 2, skippedDetached: 2, evicted: 3, reattached: 3, trimmed: 0, pending: 0, discardedInspections: 0 });
});

test('a thread opens with one read: rows, task and sending all wait for it and land together', async ({ page }) => {
  const errors = watchErrors(page);
  await exposePreviewMessages(page, { 'session-2': pairs(30, 'session-2') });
  await page.goto('/');
  await page.locator('#navigation .task-item').first().waitFor();
  await page.evaluate(() => { (window as any).__holdTask = 'session-2'; });
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseTask)).toBe('function');
  await expect(loading(page)).toHaveCount(1);
  await page.waitForTimeout(500);
  await expect(message(page, 59)).toHaveCount(0);
  await expect(page.locator('#prompt')).toBeDisabled();
  await page.evaluate(() => (window as any).__releaseTask());
  await expect(message(page, 59)).toHaveCount(1);
  await expect(loading(page)).toHaveCount(0);
  await expect(page.locator('#prompt')).toBeEnabled();
  expect(errors).toEqual([]);
});

test('a thread left while its open is out opens whole when it comes back', async ({ page }) => {
  const errors = watchErrors(page);
  await exposePreviewMessages(page, { 'session-2': pairs(30, 'session-2') });
  await page.goto('/');
  await page.locator('#navigation .task-item').first().waitFor();
  await page.evaluate(() => { (window as any).__holdTeam = 'session-2'; });
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseTeam)).toBe('function');
  await expect(message(page, 59)).toHaveCount(0);
  await expect(page.locator('#prompt')).toBeDisabled();
  await page.locator('#navigation .task-item[data-id="session-1"]').click();
  await expect(loading(page)).toHaveCount(0);
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  await page.waitForTimeout(500);
  await expect(message(page, 59)).toHaveCount(0);
  await expect(page.locator('#prompt')).toBeDisabled();
  await page.evaluate(() => (window as any).__releaseTeam());
  await expect(message(page, 59)).toHaveCount(1);
  await expect(page.locator('#prompt')).toBeEnabled();
  expect(errors).toEqual([]);
});

test('switching straight back to a thread reattaches its rows, redrawing only what changed', async ({ page }) => {
  const errors = watchErrors(page);
  await exposePreviewMessages(page, { 'session-2': pairs(30, 'session-2') });
  await page.goto('/');
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  await expect(message(page, 59)).toHaveCount(1);
  await transcriptOf(page).locator('.user-message').first().evaluate(node => node.setAttribute('data-kept', ''));
  await page.locator('#navigation .task-item[data-id="session-1"]').click();
  await expect(message(page, 59)).toHaveCount(0);
  await expect(transcriptOf(page).locator('[data-kept]')).toHaveCount(0);
  // A reply joins while the thread is away: it draws, and the rows that did not change are the same nodes.
  await page.evaluate(list => (window as any).__previewMessages['session-2'].push(...list), [say(60, 'user', 'Message 060', 'session-2'), say(61, 'assistant', 'The **new** reply', 'session-2')]);
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  // The remembered rows go back at once; the new turn draws when the thread's page arrives, then formats.
  await expect(message(page, 60)).toHaveCount(1);
  await expect(transcriptOf(page).locator('strong', { hasText: /^new$/ })).toHaveCount(1);
  await expect(transcriptOf(page).locator('[data-kept]')).toHaveCount(1);
  await expect(message(page, 59)).toHaveCount(1);
  const shown = (await drawnNumbers(page)).filter(n => n < 60);
  expect(shown).toEqual(Array.from({ length: shown.length }, (_, index) => shown[0] + index));
  expect(shown.at(-1)).toBe(59);
  expect(errors).toEqual([]);
});

test('events streaming for background threads leave an opened long thread alone', async ({ page }) => {
  const errors = watchErrors(page);
  await seed(page);
  // Several threads stream at a frame's pace for the whole test.
  await page.evaluate(() => {
    const w = window as any;
    let tick = 0;
    w.__background = setInterval(() => {
      tick++;
      for (const sessionId of ['session-1', 'session-2', 'session-3', 'session-4']) {
        w.__previewEmit('agent-event', { sessionId, kind: 'text', text: `Background words ${tick}. ` });
        if (tick % 10 === 0) w.__previewEmit('agent-event', { sessionId, kind: 'tool', text: '', data: { type: 'tool_activity', version: 1, id: `bg-${sessionId}-${tick}`, name: 'Read', status: 'completed', input: 'a.ts', output: 'x' } });
      }
    }, 16);
  });
  await row(page).click();
  await expect(message(page, 399)).toBeVisible();
  await expect(message(page, OLDEST_DRAWN)).toHaveCount(1);
  await page.waitForTimeout(600);
  await expect(message(page, OLDEST_DRAWN - 1)).toHaveCount(0);
  await scrollUntilDrawn(page, OLDEST_LOADED);
  await settled(page);
  const held = await transcriptOf(page).evaluate(node => node.scrollTop);
  expect(held).toBeLessThan(await transcriptOf(page).evaluate(node => node.scrollHeight - node.clientHeight));
  await page.evaluate(() => clearInterval((window as any).__background));
  await expect(transcriptOf(page)).not.toContainText('Background words');
  await expect(page.locator('#stream-region .turn-card.is-live')).toHaveCount(0);
  const shown = await drawnNumbers(page);
  expect(shown).toEqual(Array.from({ length: shown.length }, (_, index) => shown[0] + index));
  expect(shown.at(-1)).toBe(399);
  // WebKit reports a resize deferred to the next frame as an error; under this load that is expected and nothing threw.
  expect(errors.filter(error => !error.startsWith('ResizeObserver loop'))).toEqual([]);
});
});

test.describe('a thread with a team', () => {
  const BASE_TIME = 1_700_000_000_000;
  /** A finished team whose one worker was spawned in the turn starting at message `n`. */
  const teamFor = (sessionId: string, n: number) => ({
    sessionId, status: 'completed', round: 1, revision: 1, error: null, summary: null, updatedAt: BASE_TIME,
    config: { auto: true, workers: [], maxParallel: 0, maxRounds: 6, maxAssignments: 0, workspace: 'shared', summaryLimit: 0 },
    workers: [{ id: 'late-worker', sessionId: 'late-worker-session', profileId: 'auto', name: 'Late worker', provider: 'codex', model: 'gpt-5.5', status: 'completed', assignment: 'Part 1', summary: 'Done', error: null, dependsOn: [], files: [], readOnly: false, attempt: 1, abandoned: false, checkpoint: null, createdAt: BASE_TIME + n * 1000 + 500, updatedAt: BASE_TIME + n * 1000 + 500 }],
  });

  for (const turns of [3, 40]) {
    test(`a ${turns}-turn thread opens with its team: the workers draw in their turn with the rows`, async ({ page }) => {
      const errors = watchErrors(page);
      const lastUser = (turns - 1) * 2;
      await exposePreviewMessages(page, { 'session-2': pairs(turns, 'session-2') });
      await page.addInitScript(([team]) => { (window as any).__teams = { 'session-2': team }; (window as any).__holdTeam = 'session-2'; }, [teamFor('session-2', lastUser)] as const);
      await page.goto('/');
      await page.locator('#navigation .task-item[data-id="session-2"]').click();
      // A held team holds the whole open (open_thread): no rows draw ahead of it.
      await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseTeam)).toBe('function');
      await expect(message(page, lastUser + 1)).toHaveCount(0);
      await page.evaluate(() => (window as any).__releaseTeam());
      await expect(message(page, lastUser + 1)).toHaveCount(1);
      // The team lands with the architect module, imported on first use: slow on a loaded machine.
      const worker = transcriptOf(page).locator('.team-progress-worker[data-worker-id="late-worker"]');
      await expect(worker).toBeAttached({ timeout: 20_000 });
      // In its own turn's card, not the live host at the end.
      await expect(transcriptOf(page).locator('.turn-card .team-progress-slot .team-progress-worker[data-worker-id="late-worker"]')).toBeAttached();
      await page.waitForTimeout(500);
      await expect(worker).toBeAttached();
      expect(errors).toEqual([]);
    });
  }

  test('a remote thread whose team arrives after its rows keeps its workers', async ({ page }) => {
    const errors = watchErrors(page);
    await exposePreviewMessages(page);
    await page.addInitScript(() => { (window as any).__holdTeam = 'mirror-team'; });
    await page.goto('/');
    await page.locator('#navigation .task-item').first().waitFor();
    await page.evaluate(() => (window as any).__previewMirrorTeam());
    await page.locator('#navigation .task-item[data-id="mirror-team"]').click();
    await expect(transcriptOf(page).getByText('Split the docs work')).toBeVisible();
    await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseTeam)).toBe('function');
    await page.evaluate(() => (window as any).__releaseTeam());
    await expect(transcriptOf(page).locator('.team-progress-worker[data-worker-id="w1"]')).toBeAttached({ timeout: 20_000 });
    await page.waitForTimeout(500);
    await expect(transcriptOf(page).locator('.team-progress-worker[data-worker-id="w1"]')).toBeAttached();
    expect(errors).toEqual([]);
  });
});
