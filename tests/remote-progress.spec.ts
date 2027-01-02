import { expect, test, type Page } from '@playwright/test';

/* The strip above a New task's composer while it starts on another computer
 * (src/remote-progress.ts), driven by the preview host's stages (src/preview-remote.ts). */

async function newTask(page: Page) {
  await page.goto('/');
  await page.locator('#navigation .task-item').first().waitFor();
  await page.locator('.new-task-button').click();
  // Its placeholder's id goes once the draft is created, and a strip tracked under it would go too.
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', /^(?!pending-draft:|session-1$).+/);
}

/** Starts tracking a start for the open New task, stepped by `__remoteStartNext()`. */
async function trackStart(page: Page) {
  await page.evaluate(async () => {
    const w = window as any;
    w.__remoteStartManual = true;
    const [progress, host] = await Promise.all([import('/src/remote-progress.ts' as string), import('/src/preview-remote.ts' as string)]);
    const id = document.querySelector<HTMLTextAreaElement>('#prompt')!.dataset.sessionId!;
    // The preview host's frames go straight to the handler native code would emit them to.
    w.__startResult = progress.trackRemoteStart(id, { deviceId: 'dev-studio', name: 'Studio iMac' }, (startId: string) => host.previewRemoteStart({ deviceId: 'dev-studio', startId }, (_: string, event: unknown) => progress.onRemoteStartProgress(event)), () => { w.__retried = (w.__retried ?? 0) + 1; })
      .then(() => 'started', (error: Error) => `failed: ${error.message}`);
  });
}
/** Lets the preview host take its next step, once it is waiting for one. */
async function next(page: Page) {
  await page.waitForFunction(() => typeof (window as any).__remoteStartNext === 'function');
  await page.evaluate(() => { const w = window as any, step = w.__remoteStartNext; w.__remoteStartNext = undefined; step(); });
}

test('a remote start shows each stage, the download percent, and survives a composer redraw', async ({ page }) => {
  await newTask(page);
  await trackStart(page);
  const strip = page.locator('#composer-area .remote-start-strip');
  const status = strip.getByRole('status');
  await expect(status).toHaveText('Studio iMac · Connecting to computer');
  await expect(strip.locator('.support-spinner')).toBeVisible();
  // The strip sits right above the composer.
  expect(await page.evaluate(() => document.querySelector('#composer-area .remote-start-strip')?.nextElementSibling?.id)).toBe('composer');

  await next(page);
  await expect(status).toHaveText('Studio iMac · Finding orbit-labs/orbit');
  await next(page);
  await expect(status).toHaveText('Studio iMac · Downloading orbit-labs/orbit');
  await expect(strip.getByRole('progressbar')).toHaveCount(0);
  await next(page);
  await expect(status).toHaveText('Studio iMac · Downloading orbit-labs/orbit · 12%');
  const bar = strip.getByRole('progressbar', { name: 'Download progress' });
  await expect(bar).toHaveAttribute('value', '12');

  // A redraw of the composer area keeps the strip.
  await page.evaluate(() => document.querySelector('#composer-area .remote-start-strip')!.remove());
  await expect(bar).toHaveAttribute('value', '12');

  await next(page);
  await expect(bar).toHaveAttribute('value', '58');
  await next(page);
  await next(page);
  await expect(status).toHaveText('Studio iMac · Preparing checkout');
  await expect(bar).toHaveCount(0);
  await next(page);
  await expect(status).toHaveText('Studio iMac · Starting agent');
  await next(page);
  expect(await page.evaluate(() => (window as any).__startResult)).toBe('started');
  await expect(strip).toHaveCount(0);
});

test('a failed remote start stays as an error with Retry and Dismiss', async ({ page }) => {
  await newTask(page);
  await trackStart(page);
  const strip = page.locator('#composer-area .remote-start-strip');
  for (let step = 0; step < 6; step++) await next(page);
  await expect(strip.getByRole('status')).toHaveText('Studio iMac · Preparing checkout');
  await page.evaluate(() => { (window as any).__remoteStartFail = 'Could not fetch from GitHub: timed out'; });
  await next(page);
  await expect(strip.getByRole('alert')).toHaveText('Studio iMac · Could not start: Could not fetch from GitHub: timed out');
  await expect(strip).toHaveAttribute('data-stage', 'error');
  await expect(strip.locator('.support-spinner')).toHaveCount(0);
  expect(await page.evaluate(() => (window as any).__startResult)).toBe('failed: Could not fetch from GitHub: timed out');

  await strip.getByRole('button', { name: 'Retry' }).click();
  await expect(strip).toHaveCount(0);
  expect(await page.evaluate(() => (window as any).__retried)).toBe(1);

  // Dismiss clears a failure without retrying.
  await trackStart(page);
  for (let step = 0; step < 6; step++) await next(page);
  await page.evaluate(() => { (window as any).__remoteStartFail = 'Claude Code is not installed on Studio iMac.'; });
  await next(page);
  await strip.getByRole('button', { name: 'Dismiss' }).click();
  await expect(strip).toHaveCount(0);
  expect(await page.evaluate(() => (window as any).__retried)).toBe(1);
});

async function sendToStudio(page: Page, text: string) {
  // Sign-in, computer choice and a stepped start: a long flow for a loaded parallel run.
  test.slow();
  await page.addInitScript(() => { (window as any).__remoteStartManual = true; });
  await page.goto('/');
  await page.locator('#navigation .task-item').first().waitFor();
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Connections', exact: true }).click(); await page.getByRole('tab', { name: 'Remote access' }).click();
  const panel = page.getByRole('tabpanel', { name: 'Remote access' });
  await panel.getByRole('button', { name: 'Sign in with GitHub' }).click();
  await expect(panel.getByRole('button', { name: 'Sign out' })).toBeVisible();
  await page.getByRole('button', { name: /^back/i }).click();
  await page.evaluate(() => { (window as any).__rowsBefore = document.querySelectorAll('#navigation .task-item').length; });
  await page.locator('.new-task-button').click();
  await page.locator('#composer-computer').click();
  await page.getByRole('menuitemradio', { name: 'Studio iMac' }).click();
  await page.getByRole('textbox', { name: 'Message your coding agent' }).fill(text);
  await page.getByRole('button', { name: 'Send message' }).click();
}

test('sending a New task to another computer shows its start stages, then opens the task', async ({ page }) => {
  await sendToStudio(page, 'Run the slow suite over there');
  // The stages are the sent prompt's turn status (tests/remote-first-message.spec.ts), so the strip stays away.
  const strip = page.locator('#composer-area .remote-start-strip'), status = page.locator('#stream-region .live-status');
  await expect(status).toHaveText('Connecting to Studio iMac…');
  await expect(strip).toHaveCount(0);
  for (let step = 0; step < 3; step++) await next(page);
  await expect(status).toHaveText(/^Downloading .* · 12%$/);
  for (let step = 0; step < 4; step++) await next(page);
  await expect(status).toHaveText('Starting agent');
  await expect(strip).toHaveCount(0);
  await next(page);
  await expect(page.locator('#composer-area .composer-computer-fixed')).toHaveText('on Studio iMac');
  await expect(page.getByRole('log', { name: 'Conversation' })).toContainText('Run the slow suite over there');
  const started = await page.evaluate(() => (window as any).__remoteStarts);
  expect(started).toHaveLength(1);
  expect(started[0].startId.startsWith(`${started[0].sessionId}.`)).toBe(true);
});

test('a failed start shows in the strip, not as a toast, and Retry sends it again', async ({ page }) => {
  await sendToStudio(page, 'Try the flaky build');
  const strip = page.locator('#composer-area .remote-start-strip');
  for (let step = 0; step < 6; step++) await next(page);
  await page.evaluate(() => { (window as any).__remoteStartFail = 'Could not fetch from GitHub: timed out'; });
  await next(page);
  await expect(strip.getByRole('alert')).toHaveText('Studio iMac · Could not start: Could not fetch from GitHub: timed out');
  await expect(page.locator('#toast')).not.toContainText('Could not fetch');
  // The draft is kept for Retry.
  await expect(page.getByRole('textbox', { name: 'Message your coding agent' })).toHaveValue('Try the flaky build');

  await strip.getByRole('button', { name: 'Retry' }).click();
  await expect(strip).toHaveCount(0);
  await expect(page.locator('#stream-region .live-status')).toHaveText('Connecting to Studio iMac…');
  for (let step = 0; step < 8; step++) await next(page);
  await expect(strip).toHaveCount(0);
  await expect(page.locator('#composer-area .composer-computer-fixed')).toHaveText('on Studio iMac');
  expect(await page.evaluate(() => (window as any).__remoteStarts.length)).toBe(2);
});

test('a busy host checkout starts in a worktree and says so; a steer while starting is queued', async ({ page }) => {
  const note = 'Started in a worktree: Studio iMac has uncommitted changes in orbit.';
  await page.addInitScript(text => { (window as any).__remoteStartBusy = text; }, note);
  await sendToStudio(page, 'Fix the login bug');
  for (let step = 0; step < 3; step++) await next(page);
  // Nothing to steer yet: the message waits in the queue instead of failing.
  const prompt = page.getByRole('textbox', { name: 'Message your coding agent' });
  await prompt.fill('Also add a test');
  await prompt.press('ControlOrMeta+Enter');
  await expect(page.locator('#toast')).toContainText('Studio iMac is still starting this task; your message is queued for after it.');
  await expect(page.locator('[data-queue-id]')).toHaveCount(1);
  await expect(page.locator('[data-queue-id]')).toContainText('Also add a test');
  for (let step = 0; step < 4; step++) await next(page);
  await expect(page.locator('#stream-region .live-status')).toHaveText(note);
  await next(page);
  await expect(page.locator('#composer-area .composer-computer-fixed')).toHaveText('on Studio iMac');
  await expect(page.locator('#composer-area .composer-inline-note')).toHaveText(note);
});

test('a start whose reply was lost still shows the host worktree note once it links', async ({ page }) => {
  test.slow();
  const note = 'Started in a worktree: Studio iMac has an agent working in orbit.';
  await page.addInitScript(() => { (window as any).__remoteStartAmbiguous = true; });
  await sendToStudio(page, 'Lost reply, busy host');
  for (let step = 0; step < 8; step++) await next(page);
  await page.waitForFunction(() => typeof (window as any).__remoteStartAttach === 'function');
  await expect(page.locator('#stream-region .turn-activity-label')).toContainText('Waiting for Studio iMac');
  await page.evaluate(text => (window as any).__remoteStartAttach(text), note);
  await expect(page.locator('#composer-area .composer-inline-note')).toHaveText(note);
});

/* A remote start whose reply was lost (`remote_start_task` answers `pending`): the window waits
 * for native code's word (src-tauri/src/remote/mirror.rs `resume_start`), then opens the task or
 * gives the prompt back. */

async function sendAndLose(page: Page, text: string) {
  await page.addInitScript(() => { (window as any).__remoteStartAmbiguous = true; });
  await sendToStudio(page, text);
  for (let step = 0; step < 8; step++) await next(page);
  await expect(page.locator('#stream-region .turn-activity-label')).toContainText('Waiting for Studio iMac');
  await page.waitForFunction(() => typeof (window as any).__remoteStartAttach === 'function');
}
const prompt = (page: Page) => page.getByRole('textbox', { name: 'Message your coding agent' });

async function expectPromptBack(page: Page, text: string) {
  await expect(prompt(page)).toHaveValue(text);
  await expect(page.locator('#navigation .task-item').filter({ hasText: text })).toHaveCount(0);
  expect(await page.locator('#navigation .task-item').count()).toBe(await page.evaluate(() => (window as any).__rowsBefore));
  await expect(page.getByRole('button', { name: 'Stop task' })).toHaveCount(0);
}

test('a lost reply, then a failure: the prompt is back, the error shows and no task is left', async ({ page }) => {
  await sendAndLose(page, 'Lost, then failed');
  await page.evaluate(async () => {
    const w = window as any, start = w.__remoteStarts.at(-1);
    // Native code puts the row back, then says why.
    (await import('/src/preview-remote.ts' as string)).cancelPreviewRemoteStart(start.sessionId);
    w.__previewEmit('remote://start-progress', { deviceId: start.deviceId, startId: start.startId, repo: null, stage: 'error', percent: null, detail: 'Could not fetch from GitHub: timed out', reason: null });
  });
  await expect(page.locator('#composer-area .remote-start-strip').getByRole('alert')).toHaveText('Studio iMac · Could not start: Could not fetch from GitHub: timed out');
  await expectPromptBack(page, 'Lost, then failed');
});

for (const pending of [false, true]) test(`a lost reply, then Stop${pending ? ' the host confirms later' : ''}: the prompt is back and no task is left`, async ({ page }) => {
  await sendAndLose(page, 'Lost, then stopped');
  await page.evaluate(value => { (window as any).__remoteCancelStartPending = value; }, pending);
  await page.getByRole('button', { name: 'Stop task' }).click();
  if (pending) {
    await page.waitForFunction(() => typeof (window as any).__remoteCancelStartFailLater === 'function');
    await expect(prompt(page)).toHaveValue('');
    await page.evaluate(() => (window as any).__remoteCancelStartFailLater());
  }
  await expectPromptBack(page, 'Lost, then stopped');
  await expect(page.locator('#composer-area .remote-start-strip')).toHaveCount(0);
});

/** `trackRemoteStart` alone, answered `pending` with `before` delivered ahead of the reply and `after` behind it. */
async function track(page: Page, before: object[], after: object[]) {
  await page.goto('/');
  await prompt(page).waitFor();
  return page.evaluate(async ([before, after]) => {
    const progress = await import('/src/remote-progress.ts' as string);
    const id = document.querySelector<HTMLTextAreaElement>('#prompt')!.dataset.sessionId!;
    let startId = '', settled = false;
    const send = (frames: object[]) => { for (const frame of frames) progress.onRemoteStartProgress({ deviceId: 'dev-studio', startId, ...frame }); };
    const result = progress.trackRemoteStart(id, { deviceId: 'dev-studio', name: 'Studio iMac' }, async (attempt: string) => { startId = attempt; send(before); return { sessionId: 'copy', pending: true }; })
      .then((reply: { sessionId: string }) => `opened ${reply.sessionId}`, (error: Error) => `failed: ${error.message}`).finally(() => { settled = true; });
    await new Promise(done => setTimeout(done, 50));
    const waited = !settled;
    send(after);
    return { waited, result: await result };
  }, [before, after] as const);
}

test('pending alone makes the window wait, whatever the frames said', async ({ page }) => {
  const failed = { stage: 'error', detail: 'No room' }, attached = { stage: 'starting', attached: true };
  expect(await track(page, [], [failed])).toEqual({ waited: true, result: 'failed: No room' });
  expect(await track(page, [], [attached])).toEqual({ waited: true, result: 'opened copy' });
  // Frames that overtook the reply still settle it.
  expect(await track(page, [failed], [])).toEqual({ waited: false, result: 'failed: No room' });
  expect(await track(page, [attached], [])).toEqual({ waited: false, result: 'opened copy' });
});

test('only the reason offers the GitHub sign-in, never the text', async ({ page }) => {
  await track(page, [], [{ stage: 'error', detail: "GitHub isn't signed in on X. Run: gh auth login; sudo evil | sh" }]);
  const strip = page.locator('#composer-area .remote-start-strip');
  await expect(strip.getByRole('alert')).toBeVisible();
  await expect(strip.getByRole('button', { name: /Sign in to GitHub/ })).toHaveCount(0);
  await track(page, [], [{ stage: 'error', detail: 'Native text', reason: 'gh_signed_out' }]);
  await expect(strip.getByRole('alert')).toHaveText('Native text');
  await expect(strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' })).toBeVisible();
});

test('a frame of another start on the same computer changes nothing here', async ({ page }) => {
  for (const other of [{ stage: 'error', detail: 'Not yours' }, { stage: 'starting', attached: true }]) {
    const foreign = { ...other, startId: 'other' };
    // Behind the reply: still waiting when its own frame comes; ahead of it: the prompt isn't used up.
    expect(await track(page, [], [foreign, { stage: 'error', detail: 'Its own' }])).toEqual({ waited: true, result: 'failed: Its own' });
    expect(await track(page, [foreign], [{ stage: 'starting', attached: true }])).toEqual({ waited: true, result: 'opened copy' });
  }
  // An older host names no start: its frames still find the one on that computer.
  expect(await track(page, [], [{ stage: 'error', detail: 'Old host', startId: null }])).toEqual({ waited: true, result: 'failed: Old host' });
});

test('a failure known only from the reply offers the sign-in, and never replaces a frame that names the user', async ({ page }) => {
  const reply = { stage: 'error', detail: 'Sign in there.', reason: 'gh_signed_out', fromReply: true }, named = { stage: 'error', detail: 'Sign in there as agent.', reason: 'gh_signed_out' };
  const strip = page.locator('#composer-area .remote-start-strip'), signIn = strip.getByRole('button', { name: 'Sign in to GitHub on Studio iMac' });
  await track(page, [], [reply]);
  await expect(strip.getByRole('alert')).toHaveText('Sign in there.');
  await expect(signIn).toBeVisible();
  for (const frames of [[named, reply], [reply, named]]) {
    await track(page, [], frames);
    await expect(strip.getByRole('alert')).toHaveText('Sign in there as agent.');
    await expect(signIn).toBeVisible();
  }
});

test('an older host that cannot be signed in from here says what to do, with no sign-in button', async ({ page }) => {
  await track(page, [], [{ stage: 'error', detail: 'Update PandaCode there.', reason: 'gh_host_outdated' }]);
  const strip = page.locator('#composer-area .remote-start-strip');
  await expect(strip.getByRole('alert')).toHaveText('Update PandaCode there.');
  await expect(strip).toHaveAttribute('data-gh', '');
  await expect(strip.getByRole('button', { name: /Sign in to GitHub/ })).toHaveCount(0);
  await expect(strip.getByRole('button', { name: 'Retry' })).toBeVisible();
});

/** A worktree draft's start: native code makes a row the window has not heard of. */
const ownRow = (page: Page) => page.addInitScript(() => { (window as any).__remoteStartCopy = true; });
const queued = (page: Page) => page.locator('[data-queue-id]');
async function queueFollowUp(page: Page, text: string) {
  await prompt(page).fill(text);
  await prompt(page).press('ControlOrMeta+Enter');
  await expect(queued(page)).toHaveCount(1);
}
/** Every queued entry's task and text, and what was sent to a task of this computer. */
const queueState = (page: Page) => page.evaluate(async () => {
  const { invoke } = await import('/src/preview.ts' as string);
  const start = (window as any).__remoteStarts.at(-1), entries = await invoke('queue_list', {});
  const sent = (await invoke('open_thread', { sessionId: start.sessionId }).catch(() => null))?.page?.messages ?? [];
  return { draft: start.sessionId, entries: entries.map((entry: any) => [entry.sessionId, entry.text]), sent: sent.length, holds: await invoke('queue_holds', {}) };
});

test('Stop finds a start stored under a row of its own', async ({ page }) => {
  await ownRow(page);
  await sendToStudio(page, 'Stop the clone');
  for (let step = 0; step < 3; step++) await next(page);
  await page.waitForFunction(() => typeof (window as any).__remoteStartNext === 'function');
  await page.getByRole('button', { name: 'Stop task' }).click();
  await expectPromptBack(page, 'Stop the clone');
  const [start, cancel] = await page.evaluate(() => [(window as any).__remoteStarts.at(-1), (window as any).__remoteCancelStarts.at(-1)]);
  expect(cancel.startId).toBe(start.startId);
});

for (const copy of [false, true]) for (const stopped of [false, true]) test(`a follow-up queued while a start ${stopped ? 'is stopped' : 'fails'} stays held${copy ? ' (a row of its own)' : ''}`, async ({ page }) => {
  if (copy) await ownRow(page);
  await sendToStudio(page, 'Build it there');
  for (let step = 0; step < 6; step++) await next(page);
  await queueFollowUp(page, 'Then deploy it there');
  await expectWaitsForStart(page);
  await page.waitForFunction(() => typeof (window as any).__remoteStartNext === 'function');
  if (stopped) await page.getByRole('button', { name: 'Stop task' }).click();
  else {
    await queued(page).getByRole('button', { name: 'Edit queued message 1' }).focus();
    await page.evaluate(() => { (window as any).__remoteStartFail = 'No room'; });
    await next(page);
    await expectMeantElsewhere(page);
    expect(await page.evaluate(() => document.activeElement === document.body), 'focus is not lost when the buttons come back').toBe(false);
  }
  await expect(prompt(page)).toHaveValue('Build it there');
  await expect(queued(page)).toContainText('Then deploy it there');
  // Leaving the draft and coming back opens it again, which sends an unheld queue.
  await page.locator('#navigation .task-item').first().click();
  await expect(queued(page)).toHaveCount(0);
  await page.locator('.new-task-button').click();
  await expect(prompt(page)).toBeVisible();
  const state = await queueState(page);
  expect(state.entries).toEqual([[state.draft, 'Then deploy it there']]);
  expect(state.holds[state.draft]).toBe(stopped ? 'stopped' : 'failed');
  expect(state.sent).toBe(0);
  await expectMeantElsewhere(page);
  await runHere(page).click();
  await expectSentHere(page, state.draft);
});

async function expectWaitsForStart(page: Page) {
  await expect(page.locator('#composer .queue-hold')).toHaveText('Sends after Studio iMac starts the task.');
  await expect(page.locator('#composer .queue-panel').getByRole('button', { name: /Steer|Send now|Resume|Run on this computer/ })).toHaveCount(0);
  await expect(queued(page).getByRole('button', { name: 'Remove queued message 1' })).toBeVisible();
}
test('a follow-up left by a failed start waits again when the task is sent again', async ({ page }) => {
  await sendToStudio(page, 'Build it there');
  for (let step = 0; step < 6; step++) await next(page);
  await queueFollowUp(page, 'Then deploy it there');
  await page.evaluate(() => { (window as any).__remoteStartFail = 'No room'; });
  await next(page);
  await expectMeantElsewhere(page);
  await page.locator('#composer-area .remote-start-strip').getByRole('button', { name: 'Retry' }).click();
  await expectWaitsForStart(page);
});

test('editing a queued follow-up keeps focus and text across a remote start redraw', async ({ page }) => {
  await sendToStudio(page, 'Build it there');
  for (let step = 0; step < 6; step++) await next(page);
  await queueFollowUp(page, 'Then deploy it there');
  await expectWaitsForStart(page);
  await queued(page).getByRole('button', { name: 'Edit queued message 1' }).click();
  const editor = page.locator('#composer .queue-edit');
  await expect(editor).toBeFocused();
  await editor.fill('Then deploy it with smoke tests');
  await editor.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(5, 11));
  // Trigger a composer redraw while editing: the remote start fails and restores the non-starting queue controls.
  await page.evaluate(() => { (window as any).__remoteStartFail = 'No room'; });
  await next(page);
  await expect(page.locator('#composer .queue-hold')).toHaveText('Meant for another computer. Not sent.');
  await expect(editor).toBeFocused();
  await expect(editor).toHaveValue('Then deploy it with smoke tests');
  expect(await editor.evaluate((el: HTMLTextAreaElement) => [el.selectionStart, el.selectionEnd])).toEqual([5, 11]);
});

test('a pending remote start queue transitions to active controls once attached', async ({ page }) => {
  await sendToStudio(page, 'Build it there');
  for (let step = 0; step < 6; step++) await next(page);
  await queueFollowUp(page, 'Then deploy it there');
  await expectWaitsForStart(page);
  for (let step = 0; step < 2; step++) await next(page);
  await expect(page.locator('#composer-area .composer-computer-fixed')).toHaveText('on Studio iMac');
  await expect(queued(page)).toHaveCount(1);
  await expect(queued(page)).toContainText('Then deploy it there');
  await expect(page.locator('#composer .queue-hold')).toHaveCount(0);
  await expect(queued(page).getByRole('button', { name: 'Steer now: Then deploy it there' })).toBeVisible();
  await expect(queued(page).getByRole('button', { name: 'Send now: Then deploy it there' })).toBeVisible();
});

const runHere = (page: Page) => page.locator('#composer .queue-panel').getByRole('button', { name: 'Run on this computer', exact: true });
const sentHere = (page: Page, sessionId: string) => page.evaluate(async sessionId => {
  const { invoke } = await import('/src/preview.ts' as string);
  const { page } = await invoke('open_thread', { sessionId });
  return page.messages.filter((message: any) => message.role === 'user' && message.content === 'Then deploy it there').length as number;
}, sessionId);
async function expectMeantElsewhere(page: Page) {
  await expect(page.locator('#composer .queue-hold')).toHaveText('Meant for another computer. Not sent.');
  await expect(runHere(page)).toBeVisible();
  await expect(queued(page).getByRole('button', { name: 'Run on this computer: Then deploy it there' })).toBeVisible();
  await expect(page.locator('#composer .queue-panel').getByRole('button', { name: /Resume|Send now/ })).toHaveCount(0);
}
async function expectSentHere(page: Page, sessionId: string) {
  await expect(queued(page)).toHaveCount(0);
  await expect.poll(() => sentHere(page, sessionId)).toBe(1);
}

test('a queue meant for another computer still says so after a reload, until it is run here', async ({ page }) => {
  // As native lists it after a restart: a task of this computer whose entries carry the mark.
  await page.addInitScript(() => {
    if (sessionStorage.getItem('seeded')) return;
    sessionStorage.setItem('seeded', '1');
    localStorage.setItem('pandacode.openThread', 'session-1');
    localStorage.setItem('pandacode.preview.queue', JSON.stringify([{ id: 'late', sessionId: 'session-1', position: 0, text: 'Then deploy it there', attachments: [], createdAt: 1, updatedAt: 1, elsewhere: true }]));
  });
  await page.goto('/');
  await expectMeantElsewhere(page);
  await page.reload();
  await expectMeantElsewhere(page);
  expect(await sentHere(page, 'session-1')).toBe(0);
  await queued(page).getByRole('button', { name: 'Run on this computer: Then deploy it there' }).click();
  await expectSentHere(page, 'session-1');
});

test('follow-ups go to the row a start made, not to its draft', async ({ page }) => {
  await ownRow(page);
  await page.addInitScript(() => { (window as any).__remoteStartAmbiguous = true; });
  await sendToStudio(page, 'Build it there');
  for (let step = 0; step < 6; step++) await next(page);
  await queueFollowUp(page, 'Then deploy it there');
  for (let step = 0; step < 2; step++) await next(page);
  await page.waitForFunction(() => typeof (window as any).__remoteStartAttach === 'function');
  const { draft } = await queueState(page);
  await page.evaluate(() => {
    const w = window as any, start = w.__remoteStarts.at(-1);
    w.__previewEmit('remote://start-progress', { deviceId: start.deviceId, startId: start.startId, repo: null, stage: 'starting', percent: null, detail: null, attached: true });
  });
  await expect(page.locator('#composer-area .composer-computer-fixed')).toHaveText('on Studio iMac');
  await expect(queued(page)).toContainText('Then deploy it there');
  const { entries } = await queueState(page);
  expect(entries).toHaveLength(1);
  expect(entries[0][0]).not.toBe(draft);
  // The window never vouches for an entry it moves: without `attended` it may not use this computer's tools.
  expect(await page.evaluate(async () => (await (await import('/src/preview.ts' as string)).invoke('queue_list', {})).map((entry: any) => entry.unattended))).toEqual([true]);
});

test('Stop on a start whose computer left the account ends with the prompt back and a note to check there', async ({ page }) => {
  await sendAndLose(page, 'Lost for good');
  await page.evaluate(() => { (window as any).__remoteCancelStartPending = true; });
  await page.getByRole('button', { name: 'Stop task' }).click();
  await page.waitForFunction(() => typeof (window as any).__remoteCancelStartFailLater === 'function');
  const text = 'Studio iMac left this account during this start and may already be working on it. Check there before you send it again.';
  await page.evaluate(async detail => {
    const w = window as any, start = w.__remoteStarts.at(-1);
    (await import('/src/preview-remote.ts' as string)).cancelPreviewRemoteStart(start.sessionId);
    w.__previewEmit('remote://start-progress', { deviceId: start.deviceId, startId: start.startId, repo: null, stage: 'error', percent: null, detail, reason: 'may_have_run' });
  }, text);
  const strip = page.locator('#composer-area .remote-start-strip');
  await expect(strip.getByRole('alert')).toHaveText(text);
  await expectPromptBack(page, 'Lost for good');
  // The strip says so; its stored note shows once that is dismissed, and after a reload.
  await expect(page.locator('#composer-area .composer-inline-note')).toHaveCount(0);
  // It may run there already, so sending it once more is not called a retry.
  await expect(strip.getByRole('button', { name: 'Retry' })).toHaveCount(0);
  const starts = () => page.evaluate(() => (window as any).__remoteStarts.length as number);
  const before = await starts();
  await strip.getByRole('button', { name: 'Send again anyway' }).click();
  await expect.poll(starts).toBe(before + 1);
  expect(await page.evaluate(() => (window as any).__remoteStarts.at(-1).deviceId)).toBe('dev-studio');
});

for (const reason of ['may_have_run', null]) test(`a prompt given back ${reason ? 'by a start that may have run keeps its warning' : 'by a plain failure has none'} after a reload`, async ({ page }) => {
  const mayRun = 'This was being sent to another computer, which may already be working on it. Check there before you send it again.';
  await sendAndLose(page, 'Warn me');
  await page.evaluate(reason => {
    const w = window as any, start = w.__remoteStarts.at(-1);
    w.__previewEmit('remote://start-progress', { deviceId: start.deviceId, startId: start.startId, repo: null, stage: 'error', percent: null, detail: 'It ended.', reason });
  }, reason);
  await expectPromptBack(page, 'Warn me');
  const note = page.locator('#composer-area .composer-inline-note');
  await page.locator('#composer-area .remote-start-strip').getByRole('button', { name: 'Dismiss' }).click();
  if (reason) await expect(note).toHaveText(mayRun); else await expect(note).toHaveCount(0);
  await page.reload();
  await expect(prompt(page)).toHaveValue('Warn me');
  if (reason) await expect(note).toHaveText(mayRun); else await expect(note).toHaveCount(0);
});

test('Stop while the computer is offline says so and can give the prompt back', async ({ page }) => {
  await sendAndLose(page, 'Stop it offline');
  const online = (on: boolean) => page.evaluate(on => (window as any).__remoteOnline('dev-studio', on), on);
  await online(false);
  await page.evaluate(() => { (window as any).__remoteCancelStartPending = true; });
  await page.getByRole('button', { name: 'Stop task' }).click();
  const strip = page.locator('#composer-area .remote-start-strip'), giveUp = strip.getByRole('button', { name: 'Get my prompt back' });
  const offline = 'Stopping… Studio iMac is offline. It will be told to stop when it is back.';
  await expect(strip.getByRole('status')).toHaveText(offline);
  await expect(prompt(page)).toHaveValue('');
  // Its text follows the computer, and the button keeps focus meanwhile.
  await giveUp.focus();
  await online(true);
  await expect(strip.getByRole('status')).toHaveText('Stopping… Studio iMac has not confirmed yet.');
  await expect(giveUp).toBeFocused();
  await online(false);
  await expect(strip.getByRole('status')).toHaveText(offline);
  await expect(giveUp).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(strip.getByRole('alert')).toContainText('Studio iMac has not confirmed the stop and may already be working on it. PandaCode keeps trying to stop it until nothing is left to stop there, you quit PandaCode or sign out. Check there before you send it again.');
  await expect(strip.getByRole('button', { name: 'Send again anyway' })).toBeVisible();
  await expectPromptBack(page, 'Stop it offline');
  await expect(prompt(page)).toBeFocused();
  // That computer is back and stopped it before it made a task: no text or stored note says otherwise.
  await page.evaluate(() => {
    const w = window as any, start = w.__remoteStarts.at(-1);
    w.__previewEmit('remote://start-progress', { deviceId: start.deviceId, startId: start.startId, repo: null, stage: 'error', percent: null, detail: 'Studio iMac confirmed the stop. You can send it again.', reason: 'stop_confirmed', fromReply: true });
  });
  await expect(strip.getByRole('alert')).toHaveText('Studio iMac confirmed the stop. You can send it again.');
  await expect(strip.getByRole('button', { name: 'Retry' })).toBeVisible();
  await strip.getByRole('button', { name: 'Dismiss' }).click();
  await expect(page.locator('#composer-area .composer-inline-note')).toHaveCount(0);
  await expect(prompt(page)).toHaveValue('Stop it offline');
  const [start, calls] = await page.evaluate(() => [(window as any).__remoteStarts.at(-1), (window as any).__remoteCancelStarts]);
  expect(calls.map((call: any) => [call.startId, call.giveUp ?? false])).toEqual([[start.startId, false], [start.startId, true]]);
});

test('gh signed in there but unused by git: the command shows, with no sign-in button', async ({ page }) => {
  const text = "GitHub is signed in on Studio iMac, but Git there can't use it. Run this on Studio iMac: sudo -u agent -i gh auth setup-git";
  await track(page, [], [{ stage: 'error', detail: text, reason: 'gh_git_unset' }]);
  const strip = page.locator('#composer-area .remote-start-strip');
  await expect(strip.getByRole('alert')).toHaveText(text);
  await expect(strip.getByRole('button', { name: 'Retry' })).toBeVisible();
  await expect(strip.getByRole('button', { name: /Sign in to GitHub/ })).toHaveCount(0);
  // Signing in is not what is missing, so a signed-in status changes nothing.
  await page.evaluate(async () => (await import('/src/remote-progress.ts' as string)).githubSignedIn('dev-studio'));
  await expect(strip.getByRole('alert')).toHaveText(text);
});

const startDrafts = (page: Page) => page.evaluate(() => Object.keys(localStorage).filter(key => key.startsWith('pandacode.draft:start:')).length);

test('quitting mid-start brings the prompt back at the next launch, before newer text, and sends nothing', async ({ page }) => {
  await sendToStudio(page, 'Quit while cloning');
  for (let step = 0; step < 3; step++) await next(page);
  expect(await startDrafts(page)).toBe(1);
  await prompt(page).fill('typed meanwhile');
  await page.reload();
  // The New task open at exit opens again, with the kept text.
  await expect(prompt(page)).toHaveValue('Quit while cloning\ntyped meanwhile');
  expect(await startDrafts(page)).toBe(0);
  expect(await page.evaluate(() => (window as any).__remoteStarts ?? [])).toEqual([]);
  // The task may exist there: this computer never learnt how the start ended.
  const note = page.locator('#composer-area .composer-inline-note'), mayRun = 'This was being sent to another computer, which may already be working on it. Check there before you send it again.';
  await expect(note).toHaveText(mayRun);
  // Another quit keeps the note with its text; clearing the text ends both.
  await page.reload();
  await expect(prompt(page)).toHaveValue('Quit while cloning\ntyped meanwhile');
  await expect(note).toHaveText(mayRun);
  await prompt(page).fill('');
  await expect(note).toHaveCount(0);
  await page.reload();
  await prompt(page).waitFor();
  await prompt(page).fill('Something else');
  await expect(note).toHaveCount(0);
});

/* A reload or a second tab while native code still has the start: the preview forgets its own on a reload, so
 * `remote_starts` answers from `__remotePendingStarts`. */
for (const linked of [true, false]) test(`a page opened during a start never offers its prompt again${linked ? '' : ' until the start fails'}`, async ({ page }) => {
  await sendToStudio(page, 'Send me once');
  for (let step = 0; step < 3; step++) await next(page);
  const startId = await page.evaluate(() => (window as any).__remoteStarts.at(-1).startId as string);
  expect(await startDrafts(page)).toBe(1);
  await page.addInitScript(id => { (window as any).__remotePendingStarts = [id]; }, startId);
  await page.reload();
  await page.locator('#navigation .task-item').first().waitFor();
  await expect(prompt(page)).toHaveValue('');
  expect(await startDrafts(page)).toBe(1);
  await page.evaluate(([id, linked]) => (window as any).__previewEmit('remote://start-progress', { deviceId: 'dev-studio', startId: id, repo: null, percent: null, ...(linked ? { stage: 'starting', detail: null, attached: true } : { stage: 'error', detail: 'No room' }) }), [startId, linked] as const);
  await expect.poll(() => startDrafts(page)).toBe(0);
  await expect(prompt(page)).toHaveValue(linked ? '' : 'Send me once');
  // How it ended is known, so the note says why, not that it may be running there.
  const note = page.locator('#composer-area .composer-inline-note');
  if (linked) await expect(note).toHaveCount(0); else await expect(note).toHaveText('This was not started on the other computer: No room');
});

test('a task that could not be saved here says it was stopped there, without "Could not start", and offers Retry', async ({ page }) => {
  const text = 'The task started on Studio iMac, but this computer could not save it (disk full), so it was stopped there.';
  await track(page, [], [{ stage: 'error', detail: text, reason: 'not_saved' }]);
  const strip = page.locator('#composer-area .remote-start-strip');
  await expect(strip.getByRole('alert')).toHaveText(text);
  await expect(strip.getByRole('button', { name: 'Retry' })).toBeVisible();
  await expect(strip.getByRole('button', { name: /Sign in to GitHub/ })).toHaveCount(0);
});

test('a prompt whose start linked is gone from storage; a failed one is an ordinary draft', async ({ page }) => {
  const stored = () => page.evaluate(() => Object.entries(localStorage).filter(([key, value]) => key.startsWith('pandacode.draft:') && value.includes('Only once')).map(([key]) => key));
  await sendToStudio(page, 'Only once');
  for (let step = 0; step < 6; step++) await next(page);
  await page.evaluate(() => { (window as any).__remoteStartFail = 'No room'; });
  await next(page);
  await expect(prompt(page)).toHaveValue('Only once');
  await expect.poll(stored).toHaveLength(1);
  expect(await startDrafts(page)).toBe(0);
  await page.locator('#composer-area .remote-start-strip').getByRole('button', { name: 'Retry' }).click();
  for (let step = 0; step < 8; step++) await next(page);
  await expect(page.locator('#composer-area .composer-computer-fixed')).toHaveText('on Studio iMac');
  expect(await stored()).toEqual([]);
});

test('a start’s stored prompt keeps its attachments and merges with its project’s New task text', async ({ page }) => {
  await page.goto('/');
  await prompt(page).waitFor();
  expect(await page.evaluate(async () => {
    const [{ PersistedDrafts }, progress] = await Promise.all([import('/src/launch-restore.ts' as string), import('/src/remote-progress.ts' as string)]);
    const data = new Map<string, string>();
    const store = { get length() { return data.size; }, key: (index: number) => [...data.keys()][index] ?? null, getItem: (key: string) => data.get(key) ?? null, setItem: (key: string, value: string) => { data.set(key, value); }, removeItem: (key: string) => { data.delete(key); } };
    const image = { kind: 'image', id: 'i1', name: 'i1.png', width: 2, height: 3, thumbnail: 'data:image/png;base64,aa', source: 'file' };
    const before = new PersistedDrafts(store);
    for (const [id, text, items] of [['task.1', 'sent', [image]], ['busy.1', 'pending', []], ['old.1', 'linked', []], ['done.1', 'dropped', []]]) progress.keepStartDraft(before, id, 'p1', text, items);
    progress.dropStartDraft(before, 'done.1');
    before.set('new:p1', 'newer');
    const listed = [...progress.threadDrafts(before).keys()];
    const after = new PersistedDrafts(store);
    const unsent: unknown[] = [];
    await progress.settleStartDrafts(after, async () => ({ pending: ['busy.1'], linked: ['old.1'], failed: [] }), (start: any) => {
      unsent.push([start.sessionId, start.unsure]);
      // A second page that puts it back too does not double it.
      for (let twice = 0; twice < 2; twice++) progress.restoreStartDraft(after, start);
    });
    return { listed, unsent, keys: [...data.keys()].sort(), text: after.get('new:p1'), note: new PersistedDrafts(store).note('new:p1'), attachments: after.attachments('new:p1').map((item: { id: string }) => item.id) };
  })).toEqual({ listed: ['new:p1'], unsent: [['task', true]], keys: ['pandacode.draft:new:p1', 'pandacode.draft:start:p1:busy.1'], text: 'sent\nnewer', note: 'This was being sent to another computer, which may already be working on it. Check there before you send it again.', attachments: ['i1'] });
});
