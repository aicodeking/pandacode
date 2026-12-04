import { expect, test, type Page } from '@playwright/test';

interface TurnCheckCall {
  sessionId: string;
  result: { checked: boolean; ok?: boolean; skipped?: string; name?: string };
}

interface TurnChecksHook {
  calls: TurnCheckCall[];
  queued: { sessionId: string; text: string }[];
  sendAttempts: { sessionId: string; text: string; ok: boolean }[];
  failIds: Set<string>;
  forceSkip: string | null;
  startBlocking(sessionId: string): void;
  finishBlocking(sessionId: string): void;
  failBlocking(sessionId: string): void;
  /** Ends the run with a native `done` whose `data.outcome` is `stopped`: a stop this window never saw. */
  stopBlocking(sessionId: string): void;
  setRemote(sessionId: string, device: { id: string; name: string } | null): void;
  startTeam(sessionId: string): void;
  finishTeam(sessionId: string, status: string, councilState?: string | null): void;
  failMessagesOnce(sessionId: string): void;
  refuseNextSends(sessionId: string, count: number, message: string): void;
}

const checkCalls = (page: Page): Promise<TurnCheckCall[]> =>
  page.evaluate(() => (((window as any).__pandacodePreview?.turnChecks as TurnChecksHook | undefined)?.calls ?? []));

const queuedRepairs = (page: Page): Promise<{ sessionId: string; text: string }[]> =>
  page.evaluate(() => ((window as any).__pandacodePreview.turnChecks as TurnChecksHook).queued);

const stopButton = (page: Page) => page.getByRole('button', { name: 'Stop task', exact: true });
/** The preview streams its reply in chunks before `done`, and a slow runner stretches that: the turn's end is
 * awaited (Stop task shown while it runs, gone once its `done` re-rendered the composer), never assumed. */
async function turnFinished(page: Page): Promise<void> {
  await expect(stopButton(page)).toBeVisible({ timeout: 15_000 });
  await expect(stopButton(page)).toBeHidden({ timeout: 15_000 });
}

async function sendInTask(page: Page, taskTitle: string, message: string): Promise<void> {
  await page.locator('.task-item', { hasText: taskTitle }).first().click();
  await expect(page.locator('.task-item.selected .task-title')).toHaveText(taskTitle);
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeEnabled({ timeout: 15_000 });
  await prompt.fill(message);
  await prompt.press('Enter');
  await turnFinished(page);
}

/** Skipped checks so far, each remembered as pending for the folder's next clean run end. */
const skippedCalls = async (page: Page) => (await checkCalls(page)).filter(c => c.result.skipped);

for (const [blocker, expected] of [
  ['operation', 'Project checks will run when the folder is free. Wait for the active operation in this folder to finish first.'],
  ['exit', 'Project checks will run when the folder is free. A previous run in this folder is still shutting down.'],
]) {
  test(`a Turn check skipped by a checkout ${blocker} shows a neutral notice`, async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
    await page.goto(`/?turn-checks=${blocker}`);
    await page.getByRole('button', { name: /^New task/ }).click();
    await expect(page.getByRole('heading', { name: /^What should we build in/ })).toBeVisible({ timeout: 15_000 });
    const prompt = page.locator('#prompt');
    await expect(prompt).toBeEnabled({ timeout: 15_000 });
    await prompt.fill('Finish this turn');
    await prompt.press('Enter');
    await turnFinished(page);

    // The turn's own check runs once its `done` arrives and reports the blocker.
    await expect.poll(async () => (await checkCalls(page)).length, { timeout: 15_000 }).toBe(1);
    expect((await checkCalls(page))[0].result.skipped).toBeTruthy();
    const toast = page.locator('#toast');
    await expect(toast.getByRole('status')).toHaveText(expected, { timeout: 15_000 });
    await expect(toast).toBeVisible();
    await expect(page.locator('#toast[data-danger], #toast[data-warn]')).toHaveCount(0);
    await expect(toast.locator('.toast-count')).toHaveCount(0);
  });
}

test('two pending tasks share one check and one repair when the blocking run finishes cleanly', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 15_000 });

  // Hold session-3 running in the same folder (project-1) as session-1 and session-2.
  await page.evaluate(() => (window as any).__pandacodePreview.turnChecks.startBlocking('session-3'));

  // First task finishes while session-3 is running: the check that could only be skipped is not started, the task
  // is remembered as pending, and one neutral toast says so.
  await sendInTask(page, 'Make search feel instant', 'Finish first task');
  const toast = page.locator('#toast');
  await expect(toast.getByRole('status')).toHaveText('Project checks will run when the folder is free. Wait for the agent to finish first.', { timeout: 15_000 });
  await expect(toast).toBeVisible();
  await expect(page.locator('#toast[data-danger], #toast[data-warn]')).toHaveCount(0);
  await expect(toast.locator('.toast-count')).toHaveCount(0);

  // Second task in the same folder finishes while session-3 is still running: remembered the same way, with no
  // check call and no duplicate toast.
  await sendInTask(page, 'Refine the navigation', 'Finish second task');
  expect(await checkCalls(page)).toEqual([]);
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
  await expect.poll(() => queuedRepairs(page), { timeout: 15_000 })
    .toEqual([expect.objectContaining({ sessionId: 'session-3', text: expect.stringContaining('Project checks failed after your last turn (npm test)') })]);
  expect(await checkCalls(page)).toEqual([expect.objectContaining({ sessionId: 'session-3', result: expect.objectContaining({ checked: true, ok: false }) })]);
});

test('a failed blocking run checks nothing and queues no repair; the next clean run end in the folder checks the first pending task', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 15_000 });

  // Hold session-3 running in the same folder (project-1) as session-1 and session-2.
  await page.evaluate(() => (window as any).__pandacodePreview.turnChecks.startBlocking('session-3'));

  await sendInTask(page, 'Make search feel instant', 'Finish first pending task');
  const toast = page.locator('#toast');
  await expect(toast.getByRole('status')).toHaveText('Project checks will run when the folder is free. Wait for the agent to finish first.', { timeout: 15_000 });

  await sendInTask(page, 'Refine the navigation', 'Finish second pending task');
  expect(await checkCalls(page)).toEqual([]);

  // The blocking run fails: its tree may be half edited, so its finish neither checks the folder nor queues a
  // repair to an idle task. Both tasks stay pending. (The preview delivers the failed finish synchronously and
  // the coordinator continues in microtasks only, so a retry would already show in `calls` and `queued` here.)
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.failIds.add('session-1');
    tc.failIds.add('session-2');
    tc.failIds.add('session-3');
    tc.failBlocking('session-3');
  });
  await page.locator('.task-item', { hasText: 'Add keyboard shortcuts' }).first().click();
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Add keyboard shortcuts');
  await expect(page.locator('#composer .stop-button')).toHaveCount(0);
  expect(await checkCalls(page)).toEqual([]);
  expect(await queuedRepairs(page)).toEqual([]);
  await expect(toast).toBeHidden();

  // The next clean run end in that folder runs one check for the first pending task (session-1) and queues one
  // folder-neutral repair there. The ended task's own queue is still paused after its failure, so it takes no
  // check or repair of its own; session-2 is cleared without a second check.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.startBlocking('session-3');
    tc.finishBlocking('session-3');
  });
  await expect.poll(() => queuedRepairs(page), { timeout: 15_000 })
    .toEqual([expect.objectContaining({ sessionId: 'session-1', text: expect.stringContaining('Project checks are failing in this folder (npm test)') })]);
  expect((await checkCalls(page)).filter(c => c.result.checked).map(c => c.sessionId)).toEqual(['session-1']);
  expect(await skippedCalls(page)).toEqual([]);

  // The idle task starts on the queued repair. That turn's own failing check queues no second repair: a repair
  // delivered from the queue keeps the task's repair budget, unlike a message the user wrote.
  await expect.poll(async () => (await checkCalls(page)).filter(c => c.result.checked).map(c => c.sessionId), { timeout: 15_000 }).toEqual(['session-1', 'session-1']);
  expect(await queuedRepairs(page)).toHaveLength(1);
  expect((await checkCalls(page)).filter(c => c.sessionId === 'session-2' && c.result.checked)).toEqual([]);
});

test('a run the host reports as stopped checks nothing and queues no repair; the next clean run end there checks again', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 15_000 });

  // Hold session-3 running in the same folder (project-1) as session-1; mark both to fail so any extra check
  // would also queue a repair.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.failIds.add('session-1');
    tc.failIds.add('session-3');
    tc.startBlocking('session-3');
  });

  // session-1 finishes while session-3 runs: remembered as pending with one neutral notice and no check call.
  await sendInTask(page, 'Make search feel instant', 'Finish before a stop from the host');
  const toast = page.locator('#toast');
  await expect(toast.getByRole('status')).toHaveText('Project checks will run when the folder is free. Wait for the agent to finish first.', { timeout: 15_000 });
  expect(await checkCalls(page)).toEqual([]);
  await toast.locator('.toast-close').click();
  await expect(toast).toBeHidden();

  // The host reports session-3 stopped in a way this window never saw (Connect, the overlay, the tray, another
  // window): a done event whose outcome is "stopped", with no local stop, error or queue hold before it. Its tree
  // may be half edited, so nothing checks the folder, nothing is repaired, no timed retry is armed and no notice
  // appears. (The preview delivers that done synchronously and the coordinator continues in microtasks only, so
  // a check or repair would already show in `calls` and `queued` here.)
  await page.evaluate(() => (window as any).__pandacodePreview.turnChecks.stopBlocking('session-3'));
  await page.waitForTimeout(300);
  expect(await checkCalls(page)).toEqual([]);
  expect(await queuedRepairs(page)).toEqual([]);
  await expect(toast).toBeHidden();

  // The folder is not stuck: the next clean run end there runs the ended task's own check and queues its one
  // repair. The pending session-1 shares that result and is cleared without a check of its own.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.startBlocking('session-3');
    tc.finishBlocking('session-3');
  });
  await expect.poll(() => queuedRepairs(page), { timeout: 15_000 })
    .toEqual([expect.objectContaining({ sessionId: 'session-3', text: expect.stringContaining('Project checks failed after your last turn (npm test)') })]);
  const checked = (await checkCalls(page)).filter(c => c.result.checked).map(c => c.sessionId);
  expect(checked[0]).toBe('session-3');
  expect(checked).not.toContain('session-1');
});

test('mirrored remote tasks never run project checks', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 15_000 });

  // A task that runs on another computer, open in the window, marked so that any check would fail and queue a repair.
  await page.locator('.task-item', { hasText: 'Make search feel instant' }).first().click();
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.failIds.add('session-1');
    tc.setRemote('session-1', { id: 'dev-studio', name: 'Studio iMac' });
    tc.startBlocking('session-1');
  });
  // Its turn runs in the open thread and finishes (Stop task while it runs, then the composer back to Send with
  // the reply in the thread). That finish is when a local task's check would run: a mirrored task's runs none.
  await expect(stopButton(page)).toBeVisible({ timeout: 15_000 });
  await page.evaluate(() => (window as any).__pandacodePreview.turnChecks.finishBlocking('session-1'));
  await expect(stopButton(page)).toBeHidden({ timeout: 15_000 });
  await expect(page.getByRole('log', { name: 'Conversation', exact: true }).locator('.agent-message').last()).toContainText('Blocking run finished.', { timeout: 15_000 });
  await page.waitForTimeout(100);
  expect(await checkCalls(page)).toEqual([]);
  expect(await queuedRepairs(page)).toEqual([]);
});

test('a second skip while pending adds no toast even after dismissal; a failed run retries nothing and one skipped folder retry gives up', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 15_000 });

  const reason = 'Wait for the active operation in this folder to finish first.';
  await page.evaluate(msg => { ((window as any).__pandacodePreview.turnChecks as TurnChecksHook).forceSkip = msg; }, reason);

  // First task skips -> one neutral toast, then user dismisses it.
  await sendInTask(page, 'Make search feel instant', 'First turn during operation');
  const toast = page.locator('#toast');
  await expect(toast.getByRole('status')).toHaveText(`Project checks will run when the folder is free. ${reason}`, { timeout: 15_000 });
  await toast.locator('.toast-close').click();
  await expect(toast).toBeHidden();

  // Second task finishes in the same folder while operation still holds it:
  // only session-2 runs its own check (no concurrent retry of session-1), and no second toast appears.
  await sendInTask(page, 'Refine the navigation', 'Second turn during operation');
  await expect.poll(async () => (await checkCalls(page)).filter(c => c.sessionId === 'session-2').length, { timeout: 15_000 }).toBe(1);
  expect((await checkCalls(page)).filter(c => c.sessionId === 'session-1').length).toBe(1);
  await expect(toast).toBeHidden();

  // A blocking run failing checks nothing: its tree may be half edited. Both pending sessions wait, with no toast.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.startBlocking('session-3');
    tc.failBlocking('session-3');
  });
  expect((await checkCalls(page)).map(c => c.sessionId)).toEqual(['session-1', 'session-2']);
  await expect(toast).toBeHidden();

  // A clean run end of that task (its queue stays paused after the failure, so it takes no check of its own)
  // retries the first pending session-1 once; still skipped, both pending sessions give up with no second toast.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.startBlocking('session-3');
    tc.finishBlocking('session-3');
  });
  await expect.poll(async () => (await checkCalls(page)).map(c => c.sessionId), { timeout: 15_000 }).toEqual(['session-1', 'session-2', 'session-1']);
  await expect(toast).toBeHidden();

  // A further clean run end in the folder finds nothing pending: no more checks and no toast.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.startBlocking('session-3');
    tc.finishBlocking('session-3');
  });
  await page.waitForTimeout(300);
  expect((await checkCalls(page)).map(c => c.sessionId)).toEqual(['session-1', 'session-2', 'session-1']);
  await expect(toast).toBeHidden();
});

test('an unclean team end holds the folder unchecked, and a clean team end clears an unclean folder and checks once', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 15_000 });

  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.failIds.add('session-1');
    tc.failIds.add('session-2');
    tc.startBlocking('session-3');
  });

  // session-1 finishes while session-3 runs -> remembered as pending.
  await sendInTask(page, 'Make search feel instant', 'Finish pending before team transitions');
  expect(await checkCalls(page)).toEqual([]);

  // session-3 fails -> marks project-1's folder unclean.
  await page.evaluate(() => (window as any).__pandacodePreview.turnChecks.failBlocking('session-3'));
  expect(await checkCalls(page)).toEqual([]);

  // A team in the same folder goes active -> paused, then active -> ready with Council asking:
  // neither unclean team end checks the folder or clears the unclean marker.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.startTeam('session-2');
    tc.finishTeam('session-2', 'paused');
    tc.startTeam('session-2');
    tc.finishTeam('session-2', 'ready', 'asking');
  });
  await page.waitForTimeout(200);
  expect(await checkCalls(page)).toEqual([]);
  expect(await queuedRepairs(page)).toEqual([]);

  // A clean team end (`completed`, Council not asking) clears the unclean marker via finishTurnChecks and checks
  // pending session-1 once, queuing one folder-neutral repair.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.startTeam('session-2');
    tc.finishTeam('session-2', 'completed');
  });
  await expect.poll(() => queuedRepairs(page), { timeout: 15_000 })
    .toEqual([expect.objectContaining({ sessionId: 'session-1', text: expect.stringContaining('Project checks are failing in this folder (npm test)') })]);
  expect((await checkCalls(page)).filter(c => c.result.checked).map(c => c.sessionId)).toEqual(['session-1']);
});

test('an errored finishResponse neither freezes sibling Turn checks nor loses queued repairs on Retry', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 15_000 });

  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.failIds.add('session-1');
    tc.failIds.add('session-2');
    tc.failMessagesOnce('session-1');
  });

  // session-1 finishes cleanly, its saved-message load fails (showing Retry), and its check queues a repair.
  await sendInTask(page, 'Make search feel instant', 'Trigger response load error');
  await expect.poll(() => queuedRepairs(page), { timeout: 15_000 })
    .toEqual([expect.objectContaining({ sessionId: 'session-1' })]);
  const retryButton = page.locator('[data-action="retry-response"]');
  await expect(retryButton).toBeVisible({ timeout: 15_000 });

  // While session-1 sits in its errored finishing state with a queued repair, sibling session-2 in the same folder is
  // NOT treated as busy: its turn checks immediately instead of skipping.
  await sendInTask(page, 'Refine the navigation', 'Sibling turn while session-1 has errored finish');
  await expect.poll(async () => (await queuedRepairs(page)).map(r => r.sessionId), { timeout: 15_000 })
    .toEqual(['session-1', 'session-2']);
  // Wait for session-2's own repair turn to finish so the folder is completely idle again.
  await expect.poll(async () => (await checkCalls(page)).filter(c => c.sessionId === 'session-2' && c.result.checked).length, { timeout: 15_000 }).toBe(2);

  // Switching back to session-1 (or clicking Retry on an errored response): test clicking Retry directly on a fresh
  // errored finish in session-3 so openThread does not clear it first.
  await page.locator('.task-item', { hasText: 'Add keyboard shortcuts' }).first().click();
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Add keyboard shortcuts');
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.failIds.add('session-3');
    tc.failMessagesOnce('session-3');
  });
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeEnabled({ timeout: 15_000 });
  await prompt.fill('Turn that fails message load then retries');
  await prompt.press('Enter');
  await turnFinished(page);
  await expect(retryButton).toBeVisible({ timeout: 15_000 });
  await expect.poll(async () => (await queuedRepairs(page)).some(r => r.sessionId === 'session-3'), { timeout: 15_000 }).toBe(true);

  // Clicking Retry loads the saved response and dispatches the queued repair turn automatically.
  await retryButton.click();
  await expect(retryButton).toBeHidden({ timeout: 15_000 });
  await expect.poll(async () => (await checkCalls(page)).filter(c => c.sessionId === 'session-3' && c.result.checked).length, { timeout: 15_000 }).toBe(2);
});

test('queued follow-ups hitting a transient checkout-operation refusal restore without a hold and retry automatically', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled({ timeout: 15_000 });

  await page.locator('.task-item', { hasText: 'Make search feel instant' }).first().click();
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');

  // Hold session-1 running while two follow-ups are queued.
  await page.evaluate(() => (window as any).__pandacodePreview.turnChecks.startBlocking('session-1'));
  await expect(stopButton(page)).toBeVisible({ timeout: 15_000 });

  const prompt = page.locator('#prompt');
  for (const text of ['Follow-up after new refusal', 'Follow-up after legacy refusal']) {
    await prompt.fill(text);
    await prompt.press('Enter');
  }
  const queueRegion = page.getByRole('region', { name: 'Queued messages', exact: true });
  await expect(queueRegion.locator('.queue-row')).toHaveCount(2);

  // 1) New constant text (`OPERATION_RUNNING`): refuse the first 2 dispatch attempts, then allow.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.refuseNextSends('session-1', 2, 'Wait for the active operation in this folder to finish first.');
    tc.finishBlocking('session-1');
  });

  // Wait until the 2 refused attempts and the 3rd accepted attempt have run, then let that turn finish.
  await expect.poll(
    () => page.evaluate(() => ((window as any).__pandacodePreview.turnChecks as TurnChecksHook).sendAttempts.filter(a => a.text.includes('Follow-up after new refusal')).map(a => a.ok)),
    { timeout: 15_000 },
  ).toEqual([false, false, true]);
  await expect(queueRegion).not.toContainText('Paused');
  await expect(page.locator('#toast[data-danger]')).toHaveCount(0);

  // Before the first follow-up's turn finishes, arm 1 refusal with the legacy `lib.rs` wording for the second follow-up.
  await page.evaluate(() => {
    const tc = (window as any).__pandacodePreview.turnChecks as TurnChecksHook;
    tc.refuseNextSends('session-1', 1, 'A worktree operation is in progress for this checkout. Try again once it finishes.');
  });

  await expect.poll(
    () => page.evaluate(() => ((window as any).__pandacodePreview.turnChecks as TurnChecksHook).sendAttempts.filter(a => a.text.includes('Follow-up after legacy refusal')).map(a => a.ok)),
    { timeout: 15_000 },
  ).toEqual([false, true]);
  await expect(queueRegion).toHaveCount(0, { timeout: 15_000 });
  await expect(page.locator('#toast[data-danger]')).toHaveCount(0);
});
