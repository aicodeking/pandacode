import { expect, test, type Page } from '@playwright/test';
import type { TeamSnapshot } from '../../src/architect-types';
import { View, prompt, live, transcript, taskId, checkRuntimeErrors, installConcurrency, selectTask, startTask, settlePaint, expectCompletedResponse } from '../helpers/concurrency';

checkRuntimeErrors();


test.describe('concurrency', () => {
  for (const view of ['conversation', 'board'] as const) {
    test(`bounds background tool/status work with 500 tasks in ${view}`, async ({ page }, testInfo) => {
      test.setTimeout(60_000);
      await installConcurrency(page, 500);
      if (view === 'board') { await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click(); }
      for (let index = 1; index <= 4; index++) await startTask(page, index, view);
      await page.evaluate(() => {
        for (const task of Object.values((window as any).__concurrent.tasks) as any[]) { task.tool(); task.push('Initial response. '); }
      });
      await selectTask(page, 1, view);
      await expect(live(page)).toHaveText('Initial response.');
      await selectTask(page, 5, view);
      await prompt(page).fill('Keep this unsent draft.');
      await page.getByRole('button', { name: 'Filter projects', exact: true }).click();
      await expect(page.locator('.choice-menu')).toBeVisible();
      await settlePaint(page);
      await page.evaluate(() => {
        const metric = (window as any).__concurrencyMetric = { navigationMutations: 0, boardMutations: 0, headerMutations: 0, frames: [] as number[], observers: [] as MutationObserver[] };
        for (const [selector, key] of [['#navigation', 'navigationMutations'], ['#project-board', 'boardMutations'], ['#breadcrumb', 'headerMutations']]) {
          const host = document.querySelector(selector);
          if (!host) continue;
          const observer = new MutationObserver(records => { metric[key] += records.length; });
          observer.observe(host, { subtree: true, childList: true }); metric.observers.push(observer);
        }
        metric.composer = document.querySelector('#composer'); metric.menu = document.querySelector('.choice-menu');
        metric.rows = [...document.querySelectorAll('.choice-menu-option')];
      });
      const measurements = await page.evaluate(async () => {
        const fixture = (window as any).__concurrent, metric = (window as any).__concurrencyMetric;
        const began = performance.now();
        for (let batch = 0; batch < 20; batch++) {
          const frameStart = performance.now();
          for (let index = 2; index <= 4; index++) { const task = fixture.tasks['session-' + index]; task.status(); task.tool(); task.push('token '); }
          await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
          metric.frames.push(performance.now() - frameStart);
        }
        await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
        for (const observer of metric.observers) observer.disconnect();
        const frames = [...metric.frames].sort((a: number, b: number) => a - b);
        return { elapsedMs: performance.now() - began, p95FrameMs: frames[Math.floor(frames.length * .95)], maxFrameMs: frames.at(-1),
          navigationMutations: metric.navigationMutations, boardMutations: metric.boardMutations, headerMutations: metric.headerMutations,
          composerStable: metric.composer === document.querySelector('#composer'), menuStable: metric.menu === document.querySelector('.choice-menu'),
          rowsStable: metric.rows.every((row: Element, index: number) => row === document.querySelectorAll('.choice-menu-option')[index]) };
      });
      console.log('CONCURRENCY_METRICS', view, JSON.stringify(measurements));
      await testInfo.attach(`concurrency-${view}.json`, { body: JSON.stringify(measurements, null, 2), contentType: 'application/json' });
      expect(measurements.composerStable).toBe(true);
      expect(measurements.menuStable).toBe(true);
      expect(measurements.rowsStable).toBe(true);
      expect(measurements.navigationMutations).toBeLessThan(10);
      expect(measurements.headerMutations).toBeLessThan(10);
      expect(measurements.boardMutations).toBeLessThan(25);
      // A generous ceiling catches main-thread starvation, not machine-to-machine timing noise.
      expect(measurements.p95FrameMs).toBeLessThan(250);
      await page.keyboard.press('Escape');
      await expect(prompt(page)).toHaveValue('Keep this unsent draft.');
      await expect(live(page)).toBeHidden();
    });
  }
});

test.describe('concurrency isolation', () => {
  for (const view of ['conversation', 'board'] as const) {
    test(`keeps four interleaved responses isolated across ${view} navigation and background completion`, async ({ page }) => {
      await installConcurrency(page);
      if (view === 'board') { await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click(); }
      for (let index = 1; index <= 4; index++) await startTask(page, index, view);
      await page.evaluate(() => {
        for (let index = 1; index <= 4; index++) (window as any).__concurrent.tasks['session-' + index].push(`**Task ${index}** first segment. `);
      });
      for (const index of [1, 3, 2, 4]) {
        await selectTask(page, index, view);
        await expect(live(page)).toHaveText(`Task ${index} first segment.`);
        await expect(live(page).locator('strong')).toHaveText(`Task ${index}`);
        await page.evaluate(id => (window as any).__concurrent.tasks[id].push('Second segment. '), taskId(index));
      }
      await selectTask(page, 5, view);
      await prompt(page).fill('An unrelated task draft survives four completions.');
      await page.getByRole('button', { name: /^Model: / }).click();
      const menu = page.getByRole('dialog', { name: 'Harness and model', exact: true });
      await menu.getByRole('combobox').fill('sol');
      await page.evaluate(() => {
        (window as any).__reloadCountBeforeDone = (window as any).__concurrent.calls.filter((call: any) => call.command === 'list_sessions').length;
        (window as any).__preservedComposer = document.querySelector('#composer');
        (window as any).__preservedMenu = document.querySelector('.model-menu');
        const fixture = (window as any).__concurrent;
        for (const index of [4, 1, 3, 2]) { fixture.tasks['session-' + index].push(`Final ${index}.`); fixture.tasks['session-' + index].done(); }
      });
      await expect(menu).toHaveAttribute('data-popover-state', 'open');
      await expect(menu.getByRole('combobox')).toHaveValue('sol');
      await expect.poll(() => page.evaluate(() => (window as any).__concurrent.calls.filter((call: any) => call.command === 'list_sessions').length)).toBeGreaterThan(1);
      await settlePaint(page);
      console.log('CONCURRENT_COMPLETION_RELOADS', view, await page.evaluate(() => (window as any).__concurrent.calls.filter((call: any) => call.command === 'list_sessions').length - (window as any).__reloadCountBeforeDone));
      expect(await page.evaluate(() => ({ composer: (window as any).__preservedComposer === document.querySelector('#composer'), menu: (window as any).__preservedMenu === document.querySelector('.model-menu') }))).toEqual({ composer: true, menu: true });
      await page.keyboard.press('Escape');
      await expect(prompt(page)).toHaveValue('An unrelated task draft survives four completions.');
      const otherView: View = view === 'board' ? 'conversation' : 'board';
      await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: otherView === 'board' ? 'Board' : 'Conversation', exact: true }).click();
      for (let index = 1; index <= 4; index++) {
        await selectTask(page, index, otherView);
        await expect(transcript(page).locator('.agent-message')).toHaveCount(1);
        await expect(transcript(page).locator('.agent-message .message-content')).toHaveText(`Task ${index} first segment. Second segment. Final ${index}.`);
        await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeHidden();
      }
      await selectTask(page, 5, otherView);
      await expect(prompt(page)).toHaveValue('An unrelated task draft survives four completions.');
    });

    test(`isolates approvals, cancellation and a held completion among four ${view} tasks`, async ({ page }) => {
      await installConcurrency(page);
      if (view === 'board') { await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click(); }
      for (let index = 1; index <= 4; index++) await startTask(page, index, view);
      await page.evaluate(() => {
        const fixture = (window as any).__concurrent;
        for (let index = 1; index <= 4; index++) fixture.tasks['session-' + index].push(`Response for task ${index}. `);
        fixture.holdApprovals['session-1'] = true;
        fixture.tasks['session-1'].approval(); fixture.tasks['session-2'].approval();
      });
      await selectTask(page, 1, view);
      await expect(page.locator('.approval-bar')).toContainText('Approve operation for Concurrent task 1');
      await page.getByRole('button', { name: 'Approve', exact: true }).click();
      await expect(page.getByRole('button', { name: 'Approve', exact: true })).toBeDisabled();
      await selectTask(page, 2, view);
      await expect(page.locator('.approval-bar')).toContainText('Approve operation for Concurrent task 2');
      await expect(page.getByRole('button', { name: 'Approve', exact: true })).toBeEnabled();
      await page.getByRole('button', { name: 'Deny', exact: true }).click();
      await expect(page.locator('.approval-bar')).toHaveCount(0);
      await page.evaluate(() => (window as any).__concurrent.releaseApprovals['session-1']());
      await selectTask(page, 3, view);
      await page.getByRole('button', { name: 'Stop task', exact: true }).click();
      await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeHidden();
      const active = await page.evaluate(() => Object.entries((window as any).__concurrent.tasks).filter(([, task]: any) => task.running).map(([id]) => id));
      expect(active).toEqual(['session-1', 'session-2', 'session-4']);
      await selectTask(page, 4, view);
      await page.evaluate(() => {
        const fixture = (window as any).__concurrent; fixture.holdHistory['session-4'] = true;
        fixture.tasks['session-4'].push('Last chunk is visible before history arrives.'); fixture.tasks['session-4'].done();
      });
      await expect.poll(() => page.evaluate(() => (window as any).__concurrent.releaseHistory['session-4']?.length ?? 0)).toBeGreaterThan(0);
      await expectCompletedResponse(page, 'Response for task 4. Last chunk is visible before history arrives.');
      await selectTask(page, 2, view);
      await page.evaluate(() => {
        const fixture = (window as any).__concurrent; fixture.tasks['session-2'].push('Still working independently.');
        fixture.holdHistory['session-4'] = false; for (const release of fixture.releaseHistory['session-4']) release();
      });
      await expect(live(page)).toHaveText('Response for task 2. Still working independently.');
      await expect(transcript(page)).not.toContainText('Last chunk');
      await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
      const calls = await page.evaluate(() => (window as any).__concurrent.calls.filter((call: any) => ['respond_approval', 'stop_session'].includes(call.command)));
      expect(calls).toEqual([
        { command: 'respond_approval', sessionId: 'session-1', requestId: 'same-request-id', approved: true },
        { command: 'respond_approval', sessionId: 'session-2', requestId: 'same-request-id', approved: false },
        { command: 'stop_session', sessionId: 'session-3' },
      ]);
      await selectTask(page, 4, view);
      await expect(transcript(page).locator('.agent-message')).toHaveCount(1);
      await expectCompletedResponse(page, 'Response for task 4. Last chunk is visible before history arrives.');
    });

    test(`accepts another ${view} submission while one is pending and restores a rejected background draft`, async ({ page }) => {
      await installConcurrency(page);
      if (view === 'board') { await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click(); await selectTask(page, 1, view); }
      await page.evaluate(() => { (window as any).__concurrent.holdSends['session-1'] = true; });
      await prompt(page).fill('Restore this task one draft if submission fails.');
      await prompt(page).press('Enter');
      await expect.poll(() => page.evaluate(() => typeof (window as any).__concurrent.rejectSends['session-1'])).toBe('function');
      await selectTask(page, 2, view);
      await expect(prompt(page)).toBeEnabled();
      await prompt(page).fill('Task two starts without waiting for task one.');
      await prompt(page).press('Enter');
      await expect.poll(() => page.evaluate(() => Boolean((window as any).__concurrent.tasks['session-2']?.running))).toBe(true);
      await page.evaluate(() => {
        const fixture = (window as any).__concurrent; fixture.tasks['session-2'].push('Task two is responding.'); fixture.rejectSends['session-1']();
      });
      await expect(live(page)).toHaveText('Task two is responding.');
      await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
      await expect(page.locator('#toast')).toContainText('Controlled submission failed');
      await selectTask(page, 1, view);
      await expect(prompt(page)).toHaveValue('Restore this task one draft if submission fails.');
      await expect(prompt(page)).toBeEnabled();
      const sends = await page.evaluate(() => (window as any).__concurrent.calls.filter((call: any) => call.command === 'send_message'));
      expect(sends.map((call: any) => call.sessionId)).toEqual(['session-1', 'session-2']);
    });
  }

  test('clears a successfully submitted background draft after a delayed file read without consuming another task draft', async ({ page }) => {
    await installConcurrency(page);
    await page.getByRole('button', { name: 'Attach files for context', exact: true }).click();
    await page.getByRole('menuitem', { name: 'Project files', exact: true }).click();
    await page.getByRole('button', { name: 'Attach package.json', exact: true }).click();
    await expect(page.locator('#attachments')).toContainText('package.json');
    await page.evaluate(() => { (window as any).__concurrent.holdReads['session-1'] = true; });
    await prompt(page).fill('Send with the attached file.');
    await prompt(page).press('Enter');
    await expect.poll(() => page.evaluate(() => typeof (window as any).__concurrent.releaseReads['session-1'])).toBe('function');
    await selectTask(page, 2, 'conversation');
    await prompt(page).fill('Preserve the second task draft.');
    await page.evaluate(() => (window as any).__concurrent.releaseReads['session-1']());
    await expect.poll(() => page.evaluate(() => Boolean((window as any).__concurrent.tasks['session-1']?.running))).toBe(true);
    await expect(prompt(page)).toHaveValue('Preserve the second task draft.');
    await page.evaluate(() => { const task = (window as any).__concurrent.tasks['session-1']; task.push('Attached file received.'); task.done(); });
    await selectTask(page, 1, 'conversation');
    await expect(transcript(page)).toContainText('Attached file received.');
    await expect(prompt(page)).toHaveValue('');
    await expect(page.locator('#attachments')).toBeEmpty();
    await selectTask(page, 2, 'conversation');
    await expect(prompt(page)).toHaveValue('Preserve the second task draft.');
  });
});

test('concurrency approval expiration removes only its owning task and a late expiration cannot revive a finished task', async ({ page }) => {
  await installConcurrency(page);
  const approval = page.locator('.approval-bar');
  for (let index = 1; index <= 2; index++) {
    await startTask(page, index, 'conversation');
    await page.evaluate(id => (window as any).__concurrent.tasks[id].approval(), taskId(index));
    await expect(approval).toContainText(`Approve operation for Concurrent task ${index}`);
  }
  await page.evaluate(() => (window as any).__concurrent.tasks['session-1'].cancelApproval());
  await expect(approval).toContainText('Approve operation for Concurrent task 2');
  await selectTask(page, 1, 'conversation');
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
  await expect(approval).toHaveCount(0);
  await page.evaluate(() => {
    const fixture = (window as any).__concurrent;
    fixture.tasks['session-1'].push('Task one finished.'); fixture.tasks['session-1'].done();
  });
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeHidden();
  await expectCompletedResponse(page, 'Task one finished.');
  await expect(prompt(page)).toBeEnabled();
  await page.evaluate(() => (window as any).__concurrent.tasks['session-1'].cancelApproval());
  await settlePaint(page);
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeHidden();
  await expect(prompt(page)).toBeEnabled();
  await selectTask(page, 2, 'conversation');
  await expect(approval).toContainText('Approve operation for Concurrent task 2');
  await expect(page.getByRole('button', { name: 'Approve', exact: true })).toBeEnabled();
});

for (const edited of [false, true]) {
  test(`concurrency updates the current composer after returning during attachment preparation${edited ? ' and preserves a newer draft' : ''}`, async ({ page }) => {
    await installConcurrency(page);
    await expect(prompt(page)).toBeEnabled();
    await page.getByRole('button', { name: 'Attach files for context', exact: true }).click();
    await page.getByRole('menuitem', { name: 'Project files', exact: true }).click();
    await page.getByRole('button', { name: 'Attach package.json', exact: true }).click();
    await expect(page.locator('#attachments')).toContainText('package.json');
    await page.evaluate(() => { (window as any).__concurrent.holdReads['session-1'] = true; });
    await prompt(page).fill('Prepare this attached request.');
    await prompt(page).press('Enter');
    await expect.poll(() => page.evaluate(() => typeof (window as any).__concurrent.releaseReads['session-1'])).toBe('function');
    await selectTask(page, 2, 'conversation');
    if (!edited) await page.evaluate(() => { (window as any).__concurrent.holdSnapshot['session-1'] = true; });
    await selectTask(page, 1, 'conversation');
    if (edited) {
      await expect(prompt(page)).toBeEnabled();
      await prompt(page).fill('A newer unsent follow-up.');
    } else {
      await expect.poll(() => page.evaluate(() => typeof (window as any).__concurrent.releaseSnapshot['session-1'])).toBe('function');
      await expect(prompt(page)).toBeDisabled();
      // Only the returning selection's snapshot is held. Follow-up reads must not replace its release callback.
      await page.evaluate(() => { delete (window as any).__concurrent.holdSnapshot['session-1']; });
    }
    await page.evaluate(() => (window as any).__concurrent.releaseReads['session-1']());
    await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
    // The prompt waits for held history, then stays open during the run so follow-ups can be queued.
    if (!edited) {
      await expect(prompt(page)).toBeDisabled();
      await page.evaluate(() => (window as any).__concurrent.releaseSnapshot['session-1']());
    }
    await expect(prompt(page)).toBeEnabled();
    await expect(prompt(page)).toHaveAttribute('placeholder', /Queue a follow-up/);
    await expect(transcript(page).locator('.user-message')).toHaveCount(1);
    await expect(transcript(page)).toContainText('Prepare this attached request.');
    await page.evaluate(() => { const task = (window as any).__concurrent.tasks['session-1']; task.push('The prepared task responded.'); task.done(); });
    await expect(prompt(page)).toBeEnabled();
    await expect(prompt(page)).toHaveValue(edited ? 'A newer unsent follow-up.' : '');
    await expectCompletedResponse(page, 'The prepared task responded.');
    await expect(page.locator('#attachments')).toBeEmpty();
  });
}

test('concurrency restores a failed submission after returning to its task before admission resolves', async ({ page }) => {
  await installConcurrency(page);
  await page.evaluate(() => { (window as any).__concurrent.holdSends['session-1'] = true; });
  await prompt(page).fill('Restore after leaving and returning.');
  await prompt(page).press('Enter');
  await expect.poll(() => page.evaluate(() => typeof (window as any).__concurrent.rejectSends['session-1'])).toBe('function');
  await selectTask(page, 2, 'conversation');
  await selectTask(page, 1, 'conversation');
  await page.evaluate(() => (window as any).__concurrent.rejectSends['session-1']());
  await expect(prompt(page)).toBeEnabled();
  await expect(prompt(page)).toHaveValue('Restore after leaving and returning.');
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeHidden();
  await expect(page.locator('#toast')).toContainText('Controlled submission failed');
});

test('concurrency restores the text and project file for a rejected first send after leaving the draft', async ({ page }) => {
  await installConcurrency(page);
  await page.keyboard.press('ControlOrMeta+n');
  const field = prompt(page);
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  await expect(field).toHaveAttribute('data-session-id', /^[\da-f-]{36}$/);
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  const draft = (await field.getAttribute('data-session-id'))!;
  await page.getByRole('button', { name: 'Attach files for context', exact: true }).click();
  await page.getByRole('menuitem', { name: 'Project files', exact: true }).click();
  await page.getByRole('button', { name: 'Attach package.json', exact: true }).click();
  const chip = page.getByRole('button', { name: 'Remove package.json', exact: true });
  await expect(chip).toBeVisible();
  await page.evaluate(id => { (window as any).__concurrent.holdSends[id] = true; }, draft);
  await field.fill('Restore this first prompt and the attached file.');
  await field.press('Enter');
  await page.waitForFunction(id => typeof (window as any).__concurrent.rejectSends[id] === 'function', draft);
  await selectTask(page, 2, 'conversation');
  await page.evaluate(id => (window as any).__concurrent.rejectSends[id](), draft);
  await expect(page.locator('#toast')).toContainText('Controlled submission failed');
  await page.keyboard.press('ControlOrMeta+n');
  await expect(field).toHaveAttribute('data-session-id', draft);
  await expect(field).toHaveValue('Restore this first prompt and the attached file.');
  await expect(chip).toBeVisible();
});

test('concurrency rejects a duplicate composer send while Board Start is waiting for workspace preparation', async ({ page }) => {
  await installConcurrency(page, 3, 2);
  await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click();
  // A remembered page and team keep the composer enabled during the held refresh.
  const closeDetails = page.getByRole('button', { name: 'Close task details', exact: true });
  await selectTask(page, 2, 'board');
  await expect(prompt(page)).toBeEnabled();
  await closeDetails.click();
  await selectTask(page, 1, 'board');
  await expect(prompt(page)).toBeEnabled();
  await closeDetails.click();
  await page.evaluate(() => { (window as any).__concurrent.holdBoardOpen = 'session-2'; });
  await page.locator('[data-action="board-start"][data-id="session-2"]').click();
  await expect.poll(() => page.evaluate(() => typeof (window as any).__concurrent.releaseBoardOpen)).toBe('function');
  await expect(prompt(page)).toBeEnabled();
  await expect(prompt(page)).toHaveAttribute('data-session-id', 'session-2');
  await prompt(page).fill('This duplicate must not start another run.');
  await prompt(page).press('Enter');
  await settlePaint(page);
  const starts = () => page.evaluate(() => (window as any).__concurrent.calls.filter((call: any) => call.command === 'send_message' || call.command === 'start_task'));
  expect(await starts()).toEqual([]);
  await expect(prompt(page)).toHaveValue('This duplicate must not start another run.');
  await page.evaluate(() => (window as any).__concurrent.releaseBoardOpen());
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
  await expect.poll(starts).toEqual([
    { command: 'start_task', sessionId: 'session-2' },
    { command: 'send_message', sessionId: 'session-2', text: 'Prompt for task 2' },
  ]);
});
