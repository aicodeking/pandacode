import { expect, test, type Locator, type Page } from '@playwright/test';
import { prompt, BOOT_TIMEOUT, openComposer } from './helpers';

/* Pre-warm (src/main.ts prewarmAfterDwell, prewarmWhenIdle): a sendable Claude thread asks for its agent once it has
 * stayed open about a second, at idle priority and before the first keystroke, so the spare is ready at Enter; a switch
 * neither spawns nor kills a CLI while the opened thread draws (the left spare is retired at the dwell); typing never
 * spawns it mid-burst unless no spare was asked for, and a spare that lapsed while typing is asked again at a pause. */
const enablePrewarm = (page: Page) => page.addInitScript(() => localStorage.setItem('pandacode.prewarmClaude', '1'));
async function openWarmComposer(page: Page): Promise<Locator> {
  await enablePrewarm(page);
  return openComposer(page);
}
type WarmRequest = { sessionId: string; seq: number };
type WarmHints = { prewarm?: string[]; prewarmRemainingMs?: number; prewarmRequests?: WarmRequest[]; prewarmCancellations?: WarmRequest[] };
const warmHints = (page: Page) => page.evaluate(() => (window as Window & { __previewHints: WarmHints }).__previewHints);
const warmCalls = async (page: Page) => (await warmHints(page))?.prewarm ?? [];
/** session-2 as a Claude thread, so switching to it can warm. */
async function claudeSecondThread(page: Page): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /case ["']list_sessions["']\s*:/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, `$& session('session-2').provider = 'claude';`) });
  });
}
/** Waits for the startup thread's first warm, then types and deletes a key in its prompt, so the next thread opened
 *  dwells the usual PREWARM_DWELL_MS. Without it the browse state depends on a race: openComposer's click gives an
 *  'intent' warm (no browsing) only when it beats the boot thread's one-second dwell; a loaded run's dwell wins, and
 *  then the next thread opened without a keystroke waits PREWARM_SETTLED_DWELL_MS (src/prewarm-policy.ts). A keystroke
 *  ends browsing either way (afterTyping) and asks nothing of a live spare with an emptied prompt. */
async function settleFirstWarm(page: Page, field: Locator, id = 'session-1'): Promise<void> {
  await expect.poll(() => warmCalls(page), { message: 'the startup thread warms', timeout: BOOT_TIMEOUT }).toEqual([id]);
  await field.press('x');
  await field.press('Backspace');
  await expect(field).toHaveValue('');
}
/** The native spare's TTL (15 s in the preview) runs out on the test's clock. */
async function lapseSpare(page: Page): Promise<void> { await page.clock.runFor(15_001); }

test('an open Claude thread warms before the first keystroke, and typing asks nothing more', async ({ page }) => {
  const field = await openWarmComposer(page);
  const id = await field.getAttribute('data-session-id');
  await expect.poll(() => warmCalls(page), { message: 'warm on open, with nothing typed' }).toEqual([id]);
  await field.pressSequentially('Fix the failing test');
  await page.waitForTimeout(800);
  expect(await warmCalls(page), 'typing with a live spare spawns nothing').toEqual([id]);
  await field.fill('');
  await page.waitForTimeout(200);
  expect((await warmHints(page)).prewarmCancellations ?? [], 'an emptied prompt keeps its spare').toEqual([]);
});

test('switching threads warms the opened thread, never the left one, and cancels the outgoing spare', async ({ page }) => {
  await claudeSecondThread(page);
  await settleFirstWarm(page, await openWarmComposer(page));
  // Type and switch in one task: nothing typed in the first thread warms it again.
  await page.evaluate(() => {
    const field = document.querySelector<HTMLTextAreaElement>('#prompt')!;
    field.value = 'Typed in the first thread';
    field.dispatchEvent(new Event('input', { bubbles: true }));
    document.querySelector<HTMLElement>('#navigation .task-item[data-id="session-2"]')!.click();
  });
  const second = page.locator('#prompt[data-session-id="session-2"]');
  await expect(second).toHaveValue('');
  await expect.poll(() => warmCalls(page), { message: 'the opened thread warms with an empty prompt' }).toEqual(['session-1', 'session-2']);
  const { prewarmRequests, prewarmCancellations } = await warmHints(page);
  expect(prewarmCancellations).toEqual([{ sessionId: 'session-1', seq: expect.any(Number) }]);
  expect(prewarmCancellations![0].seq).toBeGreaterThan(prewarmRequests![0].seq);
  await second.fill('Typed in the second thread');
  await page.waitForTimeout(200);
  expect(await warmCalls(page)).toEqual(['session-1', 'session-2']);
});

test('a thread left before its dwell warms nothing, and the left spare is retired only once a thread has stayed open', async ({ page }) => {
  await claudeSecondThread(page);
  await page.clock.install();
  await settleFirstWarm(page, await openWarmComposer(page));
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
  // Two switches inside one dwell: the passed-through thread never warms and the first spare outlives both switches.
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  await expect(page.locator('#prompt[data-session-id="session-2"]')).toBeVisible();
  await page.clock.runFor(500);
  await page.locator('#navigation .task-item[data-id="session-1"]').click();
  await expect(page.locator('#prompt[data-session-id="session-1"]')).toBeVisible();
  await page.clock.runFor(500);
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  await expect(page.locator('#prompt[data-session-id="session-2"]')).toBeVisible();
  await page.clock.runFor(900);
  expect(await warmCalls(page), 'no thread warms inside its dwell').toEqual(['session-1']);
  expect((await warmHints(page)).prewarmCancellations ?? [], 'no spare is killed during a switch').toEqual([]);
  await page.clock.runFor(400);
  await expect.poll(() => warmCalls(page)).toEqual(['session-1', 'session-2']);
  const { prewarmRequests, prewarmCancellations } = await warmHints(page);
  expect(prewarmCancellations).toEqual([{ sessionId: 'session-1', seq: expect.any(Number) }]);
  expect(prewarmCancellations![0].seq).toBeLessThan(prewarmRequests![1].seq);
});

test('a ⌘N draft warms once it is created, and switching away cancels its spare', async ({ page }) => {
  const field = await openWarmComposer(page);
  await expect.poll(async () => (await warmHints(page)).prewarmRequests?.length ?? 0).toBe(1);
  await page.keyboard.press('ControlOrMeta+n');
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  await expect(field).not.toHaveAttribute('data-session-id', /^(pending-draft:|session-1$)/);
  const draftId = await field.getAttribute('data-session-id');
  await expect.poll(async () => (await warmHints(page)).prewarmRequests?.map(request => request.sessionId)).toEqual(['session-1', draftId]);
  await field.fill('Keep this draft across a switch.');
  await page.locator('#navigation .task-item[data-id="session-1"]').click();
  await expect(field).toHaveAttribute('data-session-id', 'session-1');
  await expect.poll(async () => (await warmHints(page)).prewarmCancellations?.map(request => request.sessionId)).toEqual(['session-1', draftId]);
  const { prewarmRequests, prewarmCancellations } = await warmHints(page);
  expect(prewarmCancellations![1].seq).toBeGreaterThan(prewarmRequests![1].seq);
});

test('a spare that lapses while typing is asked again only at a pause; a keystroke inside the pause restarts it', async ({ page }) => {
  await page.clock.install();
  const field = await openWarmComposer(page);
  const id = await field.getAttribute('data-session-id');
  await expect.poll(() => warmCalls(page)).toEqual([id]);
  // The clock moves only when the test moves it, so neither the typing timer nor the spare's TTL lapses on a slow runner.
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
  await field.fill('Still writing this draft');
  await lapseSpare(page);
  await field.pressSequentially(' and more');
  for (let key = 0; key < 4; key++) {
    await page.clock.runFor(400);
    await field.press('x');
  }
  expect(await warmCalls(page), 'steady typing never warms').toEqual([id]);
  await page.clock.runFor(599);
  expect(await warmCalls(page)).toEqual([id]);
  await page.clock.runFor(1);
  await expect.poll(() => warmCalls(page)).toEqual([id, id]);
});

test('a keystroke with no spare asked for warms at once', async ({ page }) => {
  await page.clock.install();
  const field = await openWarmComposer(page);
  const id = await field.getAttribute('data-session-id');
  await expect.poll(() => warmCalls(page)).toEqual([id]);
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
  // A command cancels the spare; the next ordinary keystroke asks again without waiting for a pause. The slash menu
  // makes the box a combobox, so it is read by id.
  const box = page.locator('#prompt');
  await box.fill('/compact');
  await expect.poll(async () => (await warmHints(page)).prewarmCancellations?.length ?? 0).toBe(1);
  await box.fill('O');
  await expect.poll(() => warmCalls(page)).toEqual([id, id]);
});

test('the pointer on Send warms at once when the spare has lapsed', async ({ page }) => {
  await page.clock.install();
  const field = await openWarmComposer(page);
  const id = await field.getAttribute('data-session-id');
  await expect.poll(() => warmCalls(page)).toEqual([id]);
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1_000));
  await lapseSpare(page);
  await field.fill('Ready to send');
  expect(await warmCalls(page)).toEqual([id]);
  await page.locator('#composer .send-button').hover();
  await expect.poll(() => warmCalls(page)).toEqual([id, id]);
});

test('a thread warms again when its run ends, with or without a draft; a running thread never warms', async ({ page }) => {
  test.setTimeout(60_000);
  await enablePrewarm(page);
  await page.goto('/?shortreply');
  const field = prompt(page);
  await expect(field).toBeEnabled({ timeout: BOOT_TIMEOUT });
  const id = await field.getAttribute('data-session-id');
  const stop = page.getByRole('button', { name: 'Stop task', exact: true });
  const turn = async (draft: string) => {
    await field.fill('Run the tests');
    await field.press('Enter');
    await expect(stop).toBeVisible();
    const before = await warmCalls(page);
    if (draft) await field.fill(draft);
    await page.waitForTimeout(200);
    expect(await warmCalls(page), 'a running thread never warms').toEqual(before);
    await expect(stop).toBeHidden();
    // After the run-end delay (src/prewarm-policy.ts PREWARM_STREAM_END_MS) with the reader still on the thread.
    await expect.poll(() => warmCalls(page), { message: 'sendable again: warm', timeout: 20_000 }).toEqual([...before, id]);
  };
  await turn('');
  await turn('Next, fix the failing one');
});

test('a run that ends as the reader moves straight on to another thread starts no spare for the thread left', async ({ page }) => {
  test.setTimeout(60_000);
  await claudeSecondThread(page);
  await enablePrewarm(page);
  await page.goto('/?shortreply');
  const field = prompt(page);
  await expect(field).toBeEnabled({ timeout: BOOT_TIMEOUT });
  const id = (await field.getAttribute('data-session-id'))!;
  const stop = page.getByRole('button', { name: 'Stop task', exact: true });
  await field.fill('Run the tests');
  await field.press('Enter');
  await expect(stop).toBeVisible();
  const before = await warmCalls(page);
  await expect(stop).toBeHidden();
  // Straight on to the next thread, inside the run-end delay (src/prewarm-policy.ts PREWARM_STREAM_END_MS): the thread
  // left never warms; the one opened warms at its own dwell.
  const other = id === 'session-2' ? 'session-1' : 'session-2';
  await page.locator(`#navigation .task-item[data-id="${other}"]`).click();
  await expect(field).toHaveAttribute('data-session-id', other);
  await expect.poll(() => warmCalls(page), { timeout: 10_000 }).toEqual([...before, other]);
  await page.waitForTimeout(11_000);
  expect(await warmCalls(page), 'no late warm for the thread left').toEqual([...before, other]);
});

test('opening a Claude thread warms it, with a saved draft or an empty prompt, later while browsing', async ({ page }) => {
  await claudeSecondThread(page);
  const field = await openWarmComposer(page);
  await settleFirstWarm(page, field);
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  await expect(field).toHaveAttribute('data-session-id', 'session-2');
  await expect.poll(() => warmCalls(page)).toEqual(['session-1', 'session-2']);
  await field.fill('Draft kept for later');
  await page.locator('#navigation .task-item[data-id="session-1"]').click();
  await expect(field).toHaveValue('');
  await expect.poll(() => warmCalls(page)).toEqual(['session-1', 'session-2', 'session-1']);
  // Nothing typed in session-1 since its dwell warm: the reader is browsing (src/prewarm-policy.ts), so the next thread
  // warms only once it has settled (PREWARM_SETTLED_DWELL_MS), not at the usual one-second dwell.
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  await expect(field).toHaveValue('Draft kept for later');
  await page.waitForTimeout(2_000);
  expect(await warmCalls(page), 'browsing: no warm at the one-second dwell').toEqual(['session-1', 'session-2', 'session-1']);
  await expect.poll(() => warmCalls(page), { timeout: 10_000 }).toEqual(['session-1', 'session-2', 'session-1', 'session-2']);
});
