import { expect, test, type Page } from '@playwright/test';

interface TurnCheckCall {
  sessionId: string;
  result: { checked: boolean; ok?: boolean; skipped?: string; name?: string };
}

interface TurnChecksHook {
  calls: TurnCheckCall[];
  queued: { sessionId: string; text: string }[];
  failIds: Set<string>;
  forceSkip: string | null;
  startBlocking(sessionId: string): void;
  finishBlocking(sessionId: string): void;
  failBlocking(sessionId: string): void;
  setRemote(sessionId: string, device: { id: string; name: string } | null): void;
}

const checkCalls = (page: Page): Promise<TurnCheckCall[]> =>
  page.evaluate(() => (((window as any).__pandacodePreview?.turnChecks as TurnChecksHook | undefined)?.calls ?? []));

async function sendInTask(page: Page, taskTitle: string, message: string): Promise<void> {
  await page.locator('.task-item', { hasText: taskTitle }).first().click();
  await expect(page.locator('.task-item.selected .task-title')).toHaveText(taskTitle);
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeEnabled();
  await prompt.fill(message);
  await prompt.press('Enter');
}

for (const [blocker, expected] of [
  ['operation', 'Project checks will run when the folder is free. Wait for the active operation in this folder to finish first.'],
  ['exit', 'Project checks will run when the folder is free. A previous run in this folder is still shutting down.'],
]) {
  test(`a Turn check skipped by a checkout ${blocker} shows a neutral notice`, async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
    await page.goto(`/?turn-checks=${blocker}`);
    await page.getByRole('button', { name: /^New task/ }).click();
    await expect(page.getByRole('heading', { name: /^What should we build in/ })).toBeVisible();
    const prompt = page.locator('#prompt');
    await prompt.fill('Finish this turn');
    await prompt.press('Enter');

    const toast = page.locator('#toast');
    await expect(toast.getByRole('status')).toHaveText(expected);
    await expect(toast).toBeVisible();
    await expect(page.locator('#toast[data-danger], #toast[data-warn]')).toHaveCount(0);
    await expect(toast.locator('.toast-count')).toHaveCount(0);
  });
}

test('two pending tasks share one check and one repair when the blocking run finishes cleanly', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled();

  // Hold session-3 running in the same folder (project-1) as session-1 and session-2.
  await page.evaluate(() => (window as any).__pandacodePreview.turnChecks.startBlocking('session-3'));

  // First task finishes while session-3 is running -> skipped, one neutral toast.
  await sendInTask(page, 'Make search feel instant', 'Finish first task');
  const toast = page.locator('#toast');
  await expect(toast.getByRole('status')).toHaveText('Project checks will run when the folder is free. Wait for the agent to finish first.');
  await expect(toast).toBeVisible();
  await expect(page.locator('#toast[data-danger], #toast[data-warn]')).toHaveCount(0);
  await expect(toast.locator('.toast-count')).toHaveCount(0);

  // Second task in the same folder finishes while session-3 is still running -> skipped, no duplicate toast.
  await sendInTask(page, 'Refine the navigation', 'Finish second task');
  await expect.poll(async () => (await checkCalls(page)).length).toBe(2);
  expect((await checkCalls(page)).map(c => [c.sessionId, Boolean(c.result.skipped)])).toEqual([
    ['session-1', true],
    ['session-2', true],
  ]);
  await expect(toast.locator('.toast-count')).toHaveCount(0);

  // Mark every task to fail so any extra check would also queue a repair; only session-3 should run and repair.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.failIds.add('session-1');
    tc.failIds.add('session-2');
    tc.failIds.add('session-3');
    tc.finishBlocking('session-3');
  });

  // Once session-3 finishes cleanly, only session-3 runs the folder check and queues one repair;
  // session-1 and session-2 are cleared without extra checks or repairs.
  await expect.poll(async () => page.evaluate(() => ((window as any).__pandacodePreview.turnChecks as TurnChecksHook).queued))
    .toEqual([expect.objectContaining({ sessionId: 'session-3', text: expect.stringContaining('Project checks failed after your last turn (npm test)') })]);
  expect((await checkCalls(page)).filter(c => c.result.checked).map(c => c.sessionId)).toEqual(['session-3']);
});

test('two pending tasks run one check and queue one repair for the first pending task when the blocking run fails', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled();

  await page.evaluate(() => (window as any).__pandacodePreview.turnChecks.startBlocking('session-3'));

  await sendInTask(page, 'Make search feel instant', 'Finish first pending task');
  const toast = page.locator('#toast');
  await expect(toast.getByRole('status')).toHaveText('Project checks will run when the folder is free. Wait for the agent to finish first.');

  await sendInTask(page, 'Refine the navigation', 'Finish second pending task');
  await expect.poll(async () => (await checkCalls(page)).length).toBe(2);

  // When session-3 ends with an error (no own check due), only the first pending task (session-1)
  // runs the folder check and queues one repair; session-2 is cleared without a second check or repair.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.failIds.add('session-1');
    tc.failIds.add('session-2');
    tc.failBlocking('session-3');
  });

  await expect.poll(async () => page.evaluate(() => ((window as any).__pandacodePreview.turnChecks as TurnChecksHook).queued))
    .toEqual([expect.objectContaining({ sessionId: 'session-1', text: expect.stringContaining('Project checks are failing in this folder (npm test)') })]);
  expect((await checkCalls(page)).filter(c => c.result.checked).map(c => c.sessionId)).toEqual(['session-1']);
});

test('mirrored remote tasks never run project checks', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled();

  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.failIds.add('session-1');
    tc.setRemote('session-1', { id: 'dev-studio', name: 'Studio iMac' });
  });
  await sendInTask(page, 'Make search feel instant', 'Finish remote task');
  await expect(page.getByText('Make search feel instant').first()).toBeVisible();
  await page.waitForTimeout(100);
  expect(await checkCalls(page)).toEqual([]);
});

test('a second skip while pending adds no toast even after dismissal, and gives up after one skipped retry', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled();

  const reason = 'Wait for the active operation in this folder to finish first.';
  await page.evaluate(msg => { ((window as any).__pandacodePreview.turnChecks as TurnChecksHook).forceSkip = msg; }, reason);

  // First task skips -> one neutral toast, then user dismisses it.
  await sendInTask(page, 'Make search feel instant', 'First turn during operation');
  const toast = page.locator('#toast');
  await expect(toast.getByRole('status')).toHaveText(`Project checks will run when the folder is free. ${reason}`);
  await toast.locator('.toast-close').click();
  await expect(toast).toBeHidden();

  // Second task finishes in the same folder while operation still holds it:
  // only session-2 runs its own check (no concurrent retry of session-1), and no second toast appears.
  await sendInTask(page, 'Refine the navigation', 'Second turn during operation');
  await expect.poll(async () => (await checkCalls(page)).filter(c => c.sessionId === 'session-2').length).toBe(1);
  expect((await checkCalls(page)).filter(c => c.sessionId === 'session-1').length).toBe(1);
  await expect(toast).toBeHidden();

  // A blocking run failing triggers one folder retry (first pending session-1), which is still skipped:
  // both pending sessions give up with no second toast.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.startBlocking('session-3');
    tc.failBlocking('session-3');
  });
  await expect.poll(async () => (await checkCalls(page)).filter(c => c.sessionId === 'session-1').length).toBe(2);
  expect((await checkCalls(page)).filter(c => c.sessionId === 'session-2').length).toBe(1);
  await expect(toast).toBeHidden();

  // A subsequent folder-free signal runs no further retries and shows no toast.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.startBlocking('session-3');
    tc.failBlocking('session-3');
  });
  await page.waitForTimeout(100);
  expect((await checkCalls(page)).map(c => c.sessionId)).toEqual(['session-1', 'session-2', 'session-1']);
  await expect(toast).toBeHidden();
});
