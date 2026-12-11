import { expect, test, type Page } from '@playwright/test';
import type { TeamSnapshot } from '../../src/architect-types';
import { prompt, live, transcript, taskId, checkRuntimeErrors, installConcurrency, selectTask, startTask, settlePaint, expectCompletedResponse } from '../helpers/concurrency';

checkRuntimeErrors();


test('concurrency keeps a completed response visible when an older task-selection snapshot arrives during the final history handoff', async ({ page }) => {
  await installConcurrency(page);
  await startTask(page, 1, 'conversation');
  await page.evaluate(() => (window as any).__concurrent.tasks['session-1'].push('The answer begins. '));
  await expect(live(page)).toHaveText('The answer begins.');
  await selectTask(page, 2, 'conversation');
  await page.evaluate(() => { (window as any).__concurrent.holdSnapshot['session-1'] = true; });
  await selectTask(page, 1, 'conversation');
  await expect.poll(() => page.evaluate(() => typeof (window as any).__concurrent.releaseSnapshot['session-1'])).toBe('function');
  await page.evaluate(() => {
    const fixture = (window as any).__concurrent;
    fixture.holdSnapshot['session-1'] = false;
    fixture.holdHistory['session-1'] = true;
    fixture.tasks['session-1'].push('The final answer stays visible.');
    fixture.tasks['session-1'].done();
  });
  await expect.poll(() => page.evaluate(() => (window as any).__concurrent.releaseHistory['session-1']?.length ?? 0)).toBeGreaterThan(0);
  await expectCompletedResponse(page, 'The answer begins. The final answer stays visible.');
  await page.evaluate(() => (window as any).__concurrent.releaseSnapshot['session-1']());
  await settlePaint(page);
  await expectCompletedResponse(page, 'The answer begins. The final answer stays visible.');
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeHidden();
  await expect(page.locator('.streaming-label')).toBeHidden();
  await page.evaluate(() => {
    const fixture = (window as any).__concurrent;
    fixture.holdHistory['session-1'] = false;
    for (const release of fixture.releaseHistory['session-1']) release();
  });
  await expect(prompt(page)).toBeEnabled();
  await expect(transcript(page).locator('.agent-message')).toHaveCount(1);
  await expectCompletedResponse(page, 'The answer begins. The final answer stays visible.');
});

test('concurrency ignores a rejected old selection request after the completed response has loaded', async ({ page }) => {
  await installConcurrency(page);
  await startTask(page, 1, 'conversation');
  await page.evaluate(() => (window as any).__concurrent.tasks['session-1'].push('A completed answer must remain readable.'));
  await selectTask(page, 2, 'conversation');
  await page.evaluate(() => { (window as any).__concurrent.holdSnapshot['session-1'] = true; });
  await selectTask(page, 1, 'conversation');
  await expect.poll(() => page.evaluate(() => typeof (window as any).__concurrent.rejectSnapshot['session-1'])).toBe('function');
  await page.evaluate(() => {
    const fixture = (window as any).__concurrent;
    fixture.holdSnapshot['session-1'] = false;
    fixture.tasks['session-1'].done();
  });
  await expect(prompt(page)).toBeEnabled();
  await expect(transcript(page).locator('.agent-message .message-content')).toHaveText('A completed answer must remain readable.');
  await page.evaluate(() => (window as any).__concurrent.rejectSnapshot['session-1']());
  await settlePaint(page);
  await expect(prompt(page)).toBeEnabled();
  await expect(transcript(page).locator('.agent-message .message-content')).toHaveText('A completed answer must remain readable.');
  await expect(transcript(page)).not.toContainText('Unable to load this task');
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeHidden();
});

for (const command of ['get_messages', 'get_task', 'architect_get']) {
  test(`concurrency loads the current inspector after ${command} rejects and discards the previous task result`, async ({ page }) => {
    await installConcurrency(page, 3);
    const inspector = page.locator('#inspector-content');
    await expect(inspector.locator('.changes-view')).toBeVisible();
    await page.evaluate(command => {
      const fixture = (window as any).__concurrent;
      fixture.inspectorFiles = true;
      fixture.holdInspector['session-2'] = true;
      fixture.failSelection['session-3'] = command;
    }, command);
    await selectTask(page, 2, 'conversation');
    await expect.poll(() => page.evaluate(() => typeof (window as any).__concurrent.releaseInspector['session-2'])).toBe('function');
    await expect(inspector.getByRole('status')).toHaveText('Loading changes…');
    await selectTask(page, 3, 'conversation');
    await expect(transcript(page)).toContainText('Unable to load this task');
    await page.evaluate(() => (window as any).__concurrent.releaseInspector['session-2']());
    await expect(inspector).toContainText('inspector-session-3.ts');
    await expect(inspector).not.toContainText('inspector-session-2.ts');
    await expect(inspector.getByRole('status')).toHaveCount(0);
    await page.evaluate(() => { delete (window as any).__concurrent.failSelection['session-3']; });
    await selectTask(page, 3, 'conversation');
    await expect(prompt(page)).toBeEnabled();
    await expect(transcript(page)).not.toContainText('Unable to load this task');
    await expect(inspector).toContainText('inspector-session-3.ts');
  });
}

test('concurrency keeps only the active inspector loading across rapid switches and retries a failed load', async ({ page }) => {
  await installConcurrency(page, 3);
  const inspector = page.locator('#inspector-content');
  await expect(inspector.locator('.changes-view')).toBeVisible();
  await page.evaluate(() => {
    const fixture = (window as any).__concurrent;
    fixture.inspectorFiles = true;
    fixture.holdInspector['session-2'] = fixture.holdInspector['session-3'] = true;
    fixture.failSelection['session-3'] = 'get_messages';
  });
  await selectTask(page, 2, 'conversation');
  await expect.poll(() => page.evaluate(() => typeof (window as any).__concurrent.releaseInspector['session-2'])).toBe('function');
  await selectTask(page, 3, 'conversation');
  await expect.poll(() => page.evaluate(() => typeof (window as any).__concurrent.rejectInspector['session-3'])).toBe('function');
  await page.evaluate(() => (window as any).__concurrent.releaseInspector['session-2']());
  await settlePaint(page);
  await expect(inspector.getByRole('status')).toHaveText('Loading changes…');
  await expect(inspector).not.toContainText('inspector-session-2.ts');
  await selectTask(page, 1, 'conversation');
  await expect(inspector).toContainText('inspector-session-1.ts');
  await page.evaluate(() => (window as any).__concurrent.releaseInspector['session-3']());
  await settlePaint(page);
  await expect(inspector).toContainText('inspector-session-1.ts');
  await expect(inspector).not.toContainText('inspector-session-3.ts');
  await page.evaluate(() => { delete (window as any).__concurrent.releaseInspector['session-3']; });
  await selectTask(page, 3, 'conversation');
  await expect.poll(() => page.evaluate(() => typeof (window as any).__concurrent.releaseInspector['session-3'])).toBe('function');
  await page.evaluate(() => (window as any).__concurrent.rejectInspector['session-3']());
  await expect(inspector.getByRole('alert')).toContainText('Controlled inspector load failed');
  await expect(inspector.getByRole('status')).toHaveCount(0);
  await page.evaluate(() => { (window as any).__concurrent.holdInspector['session-3'] = false; });
  await inspector.getByRole('button', { name: 'Retry', exact: true }).click();
  await expect(inspector).toContainText('inspector-session-3.ts');
  await expect(inspector.getByRole('alert')).toHaveCount(0);
});

test('concurrency sidebar timers update for background and pinned tasks and reset on a new run', async ({ page }) => {
  await installConcurrency(page, 3);
  await page.clock.install();
  await startTask(page, 1, 'conversation');
  await startTask(page, 2, 'conversation');
  const row = (index: number) => page.locator(`.task-item[data-id="${taskId(index)}"]`);
  const timer = (index: number) => row(index).locator('.task-runtime');
  await row(2).click({ button: 'right' });
  await page.getByRole('dialog', { name: 'Task actions', exact: true }).getByRole('menuitem', { name: 'Pin task', exact: true }).click();
  await expect(row(2)).toHaveAttribute('data-pinned', 'true');
  await selectTask(page, 3, 'conversation');
  await prompt(page).fill('Keep this draft while clocks update.');
  await expect(timer(1)).toBeVisible();
  await expect(timer(2)).toBeVisible();
  await expect(timer(3)).toHaveCount(0);
  await page.clock.fastForward(125000);
  await expect(timer(1)).toHaveText(/^2m \d+s$/);
  await expect(timer(2)).toHaveText(/^2m \d+s$/);
  const elapsed = await timer(1).textContent();
  await page.clock.fastForward(1000);
  await expect(timer(1)).not.toHaveText(elapsed!);
  await expect(prompt(page)).toBeFocused();
  await expect(prompt(page)).toHaveValue('Keep this draft while clocks update.');
  await row(1).click({ button: 'right' });
  await page.clock.fastForward(1000);
  await expect(page.getByRole('dialog', { name: 'Task actions', exact: true })).toBeVisible();
  await page.keyboard.press('Escape');
  await page.evaluate(() => { const task = (window as any).__concurrent.tasks['session-1']; task.push('Finished.'); task.done(); });
  await expect(timer(1)).toHaveCount(0);
  // While the row is hovered or focused its actions cover the age slot (Escape returned focus to the row).
  await page.mouse.move(700, 500);
  await prompt(page).focus();
  await expect(row(1).locator('.task-age')).toBeVisible();
  await startTask(page, 1, 'conversation');
  await expect(timer(1)).toHaveText(/^\d+s$/);
});

test('concurrency sidebar timer restores a running task from its saved prompt timestamp', async ({ page }) => {
  await page.clock.install();
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /const providers\s*=/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, "sessions[0].status = 'running'; sessions[0].lastPromptAt = now - 125000; const providers =") });
  });
  await page.goto('/');
  const timer = page.locator('.task-item[data-id="session-1"] .task-runtime');
  await expect(timer).toHaveText(/^2m \d+s$/);
  const elapsed = await timer.textContent();
  await page.clock.fastForward(1000);
  await expect(timer).not.toHaveText(elapsed!);
});

test('concurrency keeps Model picker open when clicked during the post-create_session pre-draftPaint window', async ({ page }) => {
  await installConcurrency(page);
  const initialSession = await prompt(page).getAttribute('data-session-id');
  // Hold rAF callbacks so create_session resolves and bindPendingDraft switches state.sessionId
  // while openThread is still paused at `await draftPaint`.
  await page.evaluate(() => {
    const origRaf = window.requestAnimationFrame.bind(window);
    const origCancel = window.cancelAnimationFrame.bind(window);
    let nextId = 1;
    const held = new Map<number, FrameRequestCallback>();
    (window as any).__draftRaf = {
      flush() {
        window.requestAnimationFrame = origRaf;
        window.cancelAnimationFrame = origCancel;
        const callbacks = [...held.values()];
        held.clear();
        for (const cb of callbacks) cb(performance.now());
      },
    };
    window.requestAnimationFrame = (cb: FrameRequestCallback) => {
      const id = nextId++;
      held.set(id, cb);
      return id;
    };
    window.cancelAnimationFrame = (id: number) => { held.delete(id); origCancel(id); };
  });

  await page.keyboard.press('ControlOrMeta+n');
  // Wait until create_session has resolved and bindPendingDraft has updated the prompt's session ID
  // to the created draft (no longer `pending-draft-*`), while draftPaint is still paused on the held rAF.
  await page.waitForFunction(initial => {
    const id = document.querySelector<HTMLTextAreaElement>('#prompt')?.dataset.sessionId;
    return Boolean(id && id !== initial && !id.startsWith('pending-draft-'));
  }, initialSession);

  // Click Model during that pre-draftPaint window, then restore rAFs and let paint settle.
  await page.locator('#model-picker-trigger').click();
  await page.evaluate(() => (window as any).__draftRaf.flush());
  await settlePaint(page);

  await expect(page.getByRole('dialog', { name: 'Harness and model', exact: true })).toBeVisible();
  await expect(page.locator('#model-picker-trigger')).toHaveAttribute('aria-expanded', 'true');
});
