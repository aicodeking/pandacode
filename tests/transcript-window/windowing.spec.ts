import { expect, test } from '@playwright/test';
import { accountSwitch, agentTurns, exposePreviewMessages, pairs, say, scrollTopUntil, setThread, settled, toolTurns } from '../transcript-fixtures';
import { OLDEST_DRAWN, OLDEST_LOADED, transcriptOf, message, watchErrors, seed, row, openLong, openThread, scrollUntilDrawn, drawnNumbers, stableOldest, noted, joinLastTurn, text, CARD_LIMIT, sampleCards, cardSamples } from '../helpers/transcript';

test.describe('transcript window', () => {
test('scrolling up draws older turns above the window, in order, and holds the reader', async ({ page }) => {
  const errors = watchErrors(page);
  await openLong(page);
  await settled(page);
  // Measured in the task that scrolls, so nothing can draw between the scroll and the baseline.
  const before = await transcriptOf(page).evaluate((node, text) => {
    node.scrollTop = 200;
    return [...node.querySelectorAll('.user-prose')].find(item => item.textContent === text)!.getBoundingClientRect().top;
  }, `Message ${OLDEST_DRAWN + 10}`);
  // One step: 40 more messages (ROW_BUDGET) of the 80 left, never the whole page.
  await expect(message(page, OLDEST_DRAWN - 40)).toHaveCount(1);
  await expect(message(page, OLDEST_DRAWN - 41)).toHaveCount(0);
  expect(Math.abs((await message(page, OLDEST_DRAWN + 10).boundingBox())!.y - before)).toBeLessThanOrEqual(1);
  const shown = await drawnNumbers(page);
  expect(shown).toEqual(Array.from({ length: shown.length }, (_, index) => shown[0] + index));
  expect(shown.at(-1)).toBe(399);
  expect(errors).toEqual([]);
});

test('a step up lands a slice per frame, and every frame holds the reader', async ({ page }) => {
  const errors = watchErrors(page);
  await openLong(page);
  await settled(page);
  // A whole step in one task was a 50–80 ms frame mid-scroll (A11): it now lands in slices sized to a few ms each.
  const result = await transcriptOf(page).evaluate(async (node, [text, target]) => {
    const anchor = () => [...node.querySelectorAll('.user-prose')].find(item => item.textContent === text)!;
    const batches: number[] = [], drift: number[] = [];
    const observer = new MutationObserver(records => {
      const added = records.reduce((total, record) => total + [...record.addedNodes].filter(added => added.nodeType === 1).length, 0);
      if (added) batches.push(added);
    });
    observer.observe(node, { childList: true });
    node.scrollTop = 200;
    const before = anchor().getBoundingClientRect().top, until = performance.now() + 5000;
    while (performance.now() < until && !node.textContent!.includes(target)) {
      await new Promise(resolve => requestAnimationFrame(resolve));
      drift.push(Math.abs(anchor().getBoundingClientRect().top - before));
    }
    observer.disconnect();
    return { batches, drift: Math.max(0, ...drift), done: node.textContent!.includes(target) };
  }, [`Message ${OLDEST_DRAWN + 10}`, `Message ${OLDEST_DRAWN - 40}`]);
  expect(result.done).toBe(true);
  expect(result.batches.length).toBeGreaterThan(1);
  expect(result.drift).toBeLessThanOrEqual(1);
  await expect(message(page, OLDEST_DRAWN - 41)).toHaveCount(0);
  const shown = await drawnNumbers(page);
  expect(shown).toEqual(Array.from({ length: shown.length }, (_, index) => shown[0] + index));
  expect(errors).toEqual([]);
});

test('scrolling past the loaded page fetches older messages and keeps them in order', async ({ page }) => {
  const errors = watchErrors(page);
  await openLong(page);
  await scrollUntilDrawn(page, OLDEST_LOADED - 1);
  await scrollUntilDrawn(page, OLDEST_LOADED - 60);
  const shown = await drawnNumbers(page);
  expect(shown).toEqual(Array.from({ length: shown.length }, (_, index) => shown[0] + index));
  expect(errors).toEqual([]);
});

test('a shared channel round trip leaves scrolling and find working', async ({ page }) => {
  const errors = watchErrors(page);
  await openLong(page);
  await page.locator('.sidebar-bots-bar').click();
  await page.getByRole('button', { name: 'Add bot or channel' }).click();
  await page.getByRole('menu', { name: 'Create' }).getByRole('menuitem', { name: 'New channel' }).click();
  const create = page.getByRole('dialog', { name: 'New channel' });
  await create.getByRole('textbox', { name: 'Channel name' }).fill('notes');
  await create.getByRole('button', { name: 'Create channel' }).click();
  await expect(page.locator('.conversation-pane.channel-thread .bc-channel')).toBeVisible();

  // The channel replaced the rows while the thread stayed selected: neither may reach for them.
  await transcriptOf(page).evaluate(node => { node.dispatchEvent(new Event('scroll')); node.dispatchEvent(new WheelEvent('wheel', { deltaY: -10 })); });
  await page.keyboard.press('ControlOrMeta+f');
  const find = page.getByRole('searchbox', { name: 'Find in thread' });
  await find.fill('Message');
  await find.press('Escape');
  await page.waitForTimeout(100);
  expect(errors).toEqual([]);

  await page.getByRole('button', { name: 'Back to conversation' }).click();
  await expect(message(page, 399)).toHaveCount(1);
  // The 20-message window sits within the older-turn margin of the bottom, so the pin back there may take one step up.
  await expect(message(page, OLDEST_DRAWN - 41)).toHaveCount(0);
  await scrollUntilDrawn(page, OLDEST_DRAWN - 41);
  await page.keyboard.press('ControlOrMeta+f');
  await page.getByRole('searchbox', { name: 'Find in thread' }).fill('Message 310');
  await expect(page.locator('.thread-find-count')).toHaveText('1 of 1');
  expect(errors).toEqual([]);
});

test('the first open of a running long thread draws only the window', async ({ page }) => {
  const errors = watchErrors(page);
  await seed(page);
  await page.evaluate(() => (window as any).__previewEmit('agent-event', { sessionId: 'mirror-long', kind: 'text', text: 'Still working on it.' }));
  await row(page).click();
  await expect(page.locator('#stream-region .turn-card.is-live')).toHaveCount(1);
  // The run's own reply (399) is the live card's; its prompt is the newest saved row.
  await expect(message(page, 398)).toHaveCount(1);
  await expect(message(page, OLDEST_DRAWN)).toHaveCount(1);
  await expect(message(page, OLDEST_DRAWN - 1)).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('a kept account note leaves scrolling up working and the widened window in place', async ({ page }) => {
  const errors = watchErrors(page);
  await openThread(page, noted());
  await expect(message(page, 91)).toHaveCount(1);
  await expect(message(page, 51)).toHaveCount(0);
  const spacer = transcriptOf(page).locator(':scope > .transcript-tail-spacer');
  await expect(spacer).toHaveCount(1);
  await spacer.evaluate(node => node.setAttribute('data-kept-spacer', ''));
  await joinLastTurn(page, 93);
  // The redraw left the rows listed, so the window still widens and a later redraw keeps it.
  await scrollUntilDrawn(page, 40);
  // A step lands a slice per frame, and the prefetched page may widen the window further by design: the window is
  // read once its oldest drawn message holds still. The redraw must never narrow it; a later widening is allowed.
  await settled(page);
  const widest = await stableOldest(page);
  await joinLastTurn(page, 94);
  expect((await drawnNumbers(page))[0]).toBeLessThanOrEqual(widest);
  await expect(spacer).toHaveAttribute('data-kept-spacer', '');
  expect(await spacer.evaluate(node => node === node.parentElement!.lastElementChild)).toBe(true);
  expect(errors).toEqual([]);
});

test('a page of long agent turns keeps drawing until the window can scroll', async ({ page }) => {
  const errors = watchErrors(page);
  // Thirteen messages a turn fold to one short card, so the budget's three turns cannot fill the window.
  await openThread(page, Array.from({ length: 8 }, (_, turn) => [say(turn * 13, 'user', `Question ${turn}`), ...Array.from({ length: 12 }, (_, step) => say(turn * 13 + 1 + step, 'assistant', `Step ${turn}.${step}`))]).flat());
  await expect(transcriptOf(page).getByText('Question 7', { exact: true })).toHaveCount(1);
  await expect.poll(() => transcriptOf(page).evaluate(node => node.scrollHeight - node.clientHeight)).toBeGreaterThan(0);
  await expect(transcriptOf(page).getByText('Question 4', { exact: true })).toHaveCount(1);
  expect(errors).toEqual([]);
});

test('a first page of a few huge folded cards fetches older pages until the window can scroll', async ({ page }) => {
  const errors = watchErrors(page);
  // Fifty messages a turn (a prompt and 49 tools) fold to one short card: the first page of 100 is two cards.
  const tool = (n: number) => JSON.stringify({ type: 'tool_activity', version: 1, id: `f${n}`, name: 'Read', status: 'completed', input: `src/f-${n}.ts`, output: 'x' });
  const list = Array.from({ length: 12 }, (_, turn) => [say(turn * 50, 'user', `Ask ${String(turn).padStart(2, '0')}`), ...Array.from({ length: 49 }, (_, step) => say(turn * 50 + 1 + step, 'tool', tool(turn * 50 + 1 + step)))]).flat();
  await openThread(page, list);
  await expect(transcriptOf(page).getByText('Ask 11', { exact: true })).toHaveCount(1);
  await expect.poll(() => transcriptOf(page).evaluate(node => node.scrollHeight - node.clientHeight), { timeout: 15_000 }).toBeGreaterThan(0);
  // Turns from a fetched page are drawn, in order.
  await expect(transcriptOf(page).getByText('Ask 09', { exact: true })).toHaveCount(1);
  const asks = await transcriptOf(page).evaluate(node => [...(node.textContent ?? '').matchAll(/Ask (\d\d)/g)].map(match => Number(match[1])));
  expect(asks).toEqual([...asks].sort((a, b) => a - b));
  expect(errors).toEqual([]);
});

test('coming back to the bottom gives widened turns back without moving the reader', async ({ page }) => {
  const errors = watchErrors(page);
  await openLong(page);
  const spacer = transcriptOf(page).locator(':scope > .transcript-tail-spacer');
  await expect(spacer).toHaveCount(1);
  await spacer.evaluate(node => node.setAttribute('data-kept-spacer', ''));
  await scrollUntilDrawn(page, OLDEST_LOADED);
  const widened = (await drawnNumbers(page)).length;
  await transcriptOf(page).evaluate(node => { node.scrollTop = node.scrollHeight; });
  await expect.poll(async () => (await drawnNumbers(page)).length, { timeout: 5000 }).toBeLessThan(widened);
  expect(await transcriptOf(page).evaluate(node => node.scrollHeight - node.scrollTop - node.clientHeight)).toBeLessThanOrEqual(2);
  await expect(message(page, 399)).toBeInViewport();
  // It stays narrow on its own, and the turns come back as any older ones do.
  const narrowed = (await drawnNumbers(page))[0];
  await page.waitForTimeout(800);
  expect((await drawnNumbers(page))[0]).toBe(narrowed);
  await scrollUntilDrawn(page, narrowed - 1);
  const shown = await drawnNumbers(page);
  expect(shown).toEqual(Array.from({ length: shown.length }, (_, index) => shown[0] + index));
  await expect(spacer).toHaveAttribute('data-kept-spacer', '');
  expect(await spacer.evaluate(node => node === node.parentElement!.lastElementChild)).toBe(true);
  expect(errors).toEqual([]);
});

test('a fetched page that joins the oldest drawn turn redraws only that turn', async ({ page }) => {
  const errors = watchErrors(page);
  await exposePreviewMessages(page);
  await seed(page);
  // 150 messages: the first page cuts a turn, so the older page's last messages join the oldest drawn one.
  await setThread(page, 'mirror-long', [...pairs(25), say(50, 'user', 'Message 050'), ...Array.from({ length: 99 }, (_, step) => say(51 + step, step % 3 === 2 ? 'user' : 'assistant', `Message ${String(51 + step).padStart(3, '0')}`))]);
  await row(page).click();
  await expect(message(page, 149)).toHaveCount(1);
  await scrollUntilDrawn(page, 50);
  const kept = await transcriptOf(page).evaluate(node => { const last = node.querySelector('article.message:last-of-type')!; (window as any).__kept = last; return last.textContent; });
  expect(kept).toBeTruthy();
  await scrollUntilDrawn(page, 49);
  await scrollUntilDrawn(page, 0);
  expect(await transcriptOf(page).evaluate(node => node.contains((window as any).__kept))).toBe(true);
  const shown = await drawnNumbers(page);
  expect(shown).toEqual(Array.from({ length: 150 }, (_, index) => index));
  expect(errors).toEqual([]);
});

test('opening a long thread draws its window and never widens while pinned', async ({ page }) => {
  const errors = watchErrors(page);
  await exposePreviewMessages(page);
  await seed(page);
  // A page of 16 turns, and a window short enough that the pin sits inside ROWS_MARGIN of the top.
  await setThread(page, 'mirror-long', agentTurns(16));
  await sampleCards(page);
  await row(page).click();
  await expect(text(page, 'Result 015')).toHaveCount(1);
  const opened = await transcriptOf(page).locator('.turn-card').count();
  expect(opened).toBeLessThanOrEqual(CARD_LIMIT);
  // Past the trim's settle, so a draw-then-trim would have shown in the samples.
  await page.waitForTimeout(900);
  const top = await transcriptOf(page).evaluate(node => node.scrollTop);
  expect(top, 'the pin is within reach of the top').toBeLessThan(1600);
  expect(await transcriptOf(page).evaluate(node => node.scrollHeight - node.scrollTop - node.clientHeight)).toBeLessThanOrEqual(2);
  const settled = await transcriptOf(page).locator('.turn-card').count();
  expect(settled).toBe(opened);
  expect(Math.max(...await cardSamples(page))).toBeLessThanOrEqual(settled);

  // Coming back draws from the remembered page (main.ts threadPages: the newest OPEN_PAGE_LIMIT = 50 of the 96 messages,
  // so turn 7 onwards; W15), not the window the first read drew: once settled, its newest turns, consecutive, and the
  // window holds still after that. (The preview passes through the whole thread on the way: see the W18 report.)
  await page.locator('#navigation .task-item[data-id="session-1"]').click();
  await expect(text(page, 'Result 015')).toHaveCount(0);
  await sampleCards(page);
  await row(page).click();
  await expect(text(page, 'Result 015')).toHaveCount(1);
  const drawnResults = () => transcriptOf(page).evaluate(node => [...node.querySelectorAll('.turn-card')]
    .map(card => Number(/Result (\d{3})/.exec(card.textContent ?? '')?.[1] ?? -1)));
  await page.waitForTimeout(900);
  const back = await drawnResults();
  expect(back.length).toBeGreaterThan(0);
  expect(back.length).toBeLessThanOrEqual(settled);
  expect(back).toEqual(Array.from({ length: back.length }, (_, index) => 16 - back.length + index));
  expect(back[0], 'every drawn turn is in the remembered page').toBeGreaterThanOrEqual(Math.floor((96 - 50) / 6));
  expect((await cardSamples(page)).at(-1)).toBe(back.length);
  await page.waitForTimeout(900);
  expect(await drawnResults()).toEqual(back);
  expect(errors).toEqual([]);
});

test('a trim keeps the folds the reader opened, for when the turns come back', async ({ page }) => {
  const errors = watchErrors(page);
  const note = accountSwitch(14, 'Moved to the backup account');
  const list = toolTurns(25);
  // In turn 1, after its reply.
  await openThread(page, [...list.slice(0, 8), note, ...list.slice(8)]);
  await expect(text(page, 'Result 024')).toHaveCount(1);
  await scrollTopUntil(page, '#transcript', 'Prompt 001');

  const card = transcriptOf(page).locator('.turn-card').filter({ hasText: 'Result 001' });
  await card.locator('.turn-activity-summary').click();
  await card.locator('details.tool-trace > summary').first().click();
  await expect(card.locator('details.tool-trace').first().locator('.tool-activity-body')).toContainText('contents');
  await transcriptOf(page).locator('details.account-switch-note > summary').click();
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());

  await transcriptOf(page).evaluate(node => { node.scrollTop = node.scrollHeight; });
  await expect(text(page, 'Prompt 001')).toHaveCount(0, { timeout: 5000 });
  await expect(transcriptOf(page).locator('details.account-switch-note')).toHaveCount(0);

  await scrollTopUntil(page, '#transcript', 'Prompt 001');
  await expect(card.locator('details.turn-activity')).toHaveAttribute('open', '');
  await expect(card.locator('details.tool-trace').first()).toHaveAttribute('open', '');
  await expect(card.locator('details.tool-trace').first().locator('.tool-activity-body')).toContainText('contents');
  await expect(transcriptOf(page).locator('details.account-switch-note')).toHaveAttribute('open', '');
  await expect(card.locator('details.tool-trace').nth(1)).not.toHaveAttribute('open', '');
  expect(errors).toEqual([]);
});

test('a fetched page joining the only drawn turn keeps its workers and threads card', async ({ page }) => {
  const errors = watchErrors(page);
  await exposePreviewMessages(page);
  await page.goto('/');
  await page.locator('#navigation .task-item').first().waitFor();
  await page.waitForFunction(() => typeof (window as any).__orchestrationEnable === 'function' && typeof (window as any).__machineChild === 'function');
  const launch = await page.evaluate(() => {
    const w = window as any;
    w.__orchestrationEnable(true);
    w.__previewMirrorTeam();
    w.__machineChild('mirror-team', { title: 'Side thread', status: 'idle', machine: { id: 'dev-mini', name: 'ProMini' }, launch: true });
    return w.__previewMessages['mirror-team'].at(-1);
  });
  const SESSION = 'mirror-team', at = 1_700_000_000_000, later = Date.now() + 3_600_000;
  const label = (n: number) => `Message ${String(n).padStart(3, '0')}`;
  // One turn of 50 messages holding the launch, cut by the first page at message 20; the workers belong to it.
  const first = Array.from({ length: 50 }, (_, n) => n === 45 ? { ...launch, id: 100_045, createdAt: at } : say(n, n ? 'assistant' : 'user', label(n), SESSION, at));
  const rest = Array.from({ length: 35 }, (_, turn) => [say(50 + turn * 2, 'user', label(50 + turn * 2), SESSION, later + turn * 2000), say(51 + turn * 2, 'assistant', label(51 + turn * 2), SESSION, later + turn * 2000 + 1000)]).flat();
  await setThread(page, SESSION, [...first, ...rest]);
  await page.locator('#navigation .task-item').filter({ hasText: 'Remote team task' }).click();
  await expect(message(page, 119)).toHaveCount(1);
  await scrollUntilDrawn(page, 0);
  await expect(transcriptOf(page).locator('.machine-threads')).toHaveCount(1);
  await expect(transcriptOf(page).locator('.team-progress-slot:not([hidden]) .team-progress')).toHaveCount(1);
  expect(errors).toEqual([]);
});
});
