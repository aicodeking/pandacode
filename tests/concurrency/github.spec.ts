import { expect, test, type Page } from '@playwright/test';
import type { TeamSnapshot } from '../../src/architect-types';
import { live, checkRuntimeErrors } from '../helpers/concurrency';

checkRuntimeErrors();


for (const field of ['body', 'title', 'base'] as const) {
  test(`concurrency PR dialog cancels waiting submit when user edits ${field} mid-hydration`, async ({ page }) => {
    const fullDescription = 'Pending hydration pull request body. '.repeat(22) + 'COMPLETE-TAIL';
    expect(fullDescription.length).toBeGreaterThan(512);
    await page.route('**/src/preview.ts*', async route => {
      const response = await route.fetch();
      const source = await response.text();
      const providersMarker = /const providers\s*=/;
      const switchMarker = /switch\s*\(command\)\s*\{/;
      expect(source).toMatch(providersMarker);
      expect(source).toMatch(switchMarker);
      const body = source
        .replace(providersMarker, `sessions[0].taskDescription = ${JSON.stringify(fullDescription)}; const providers =`)
        .replace(switchMarker, `
          if (command === 'github_status') window.__prGithubReady = true;
          if (command === 'get_task' && args.sessionId === 'session-1' && window.__holdPrTask) {
            await new Promise(resolve => { window.__releasePrTask = resolve; });
          }
          if (command === 'github_create_pull_request') {
            const co = checkoutGit(args.sessionId);
            co.files = [];
            if (!co.branch || co.branch === args.base) co.branch = 'feat/pr-' + args.sessionId;
            (window.__prSubmits ??= []).push({ sessionId: args.sessionId, title: args.title, body: args.body, base: args.base });
          }
          switch (command) {
        `);
      await route.fulfill({ response, body });
    });
    await page.goto('/');
    await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
    await page.waitForFunction(() => Boolean((window as any).__prGithubReady));

    await page.evaluate(() => { (window as any).__holdPrTask = true; (window as any).__releasePrTask = undefined; });
    await page.locator('#branch-chip').click();
    await page.getByRole('dialog', { name: 'Branch and worktree', exact: true }).getByRole('menuitem', { name: /Push & open pull request/ }).click();
    const dialog = page.getByRole('dialog', { name: 'Push & open pull request', exact: true });
    const bodyField = dialog.locator('#pr-body');
    const titleField = dialog.locator('#pr-title');
    const baseField = dialog.locator('#pr-base');
    const submit = dialog.getByRole('button', { name: 'Push & open pull request', exact: true });
    await page.waitForFunction(() => typeof (window as any).__releasePrTask === 'function');

    await submit.click();
    await expect(submit).toBeDisabled();
    if (field === 'body') await bodyField.fill('Ready body');
    if (field === 'title') await titleField.fill('Ready title');
    if (field === 'base') await baseField.selectOption('release/1.4');

    const submits = () => page.evaluate(() => ((window as any).__prSubmits ?? []) as { sessionId: string; title: string; body: string; base: string }[]);
    await expect(dialog).toBeVisible();
    await expect(submit).toBeEnabled();
    expect(await submits()).toEqual([]);

    await submit.click();
    if (field !== 'body') {
      await expect(submit).toBeDisabled();
      // Simulate live values updated without input/change notifications while hydration is pending.
      await titleField.evaluate((title: HTMLInputElement) => { title.value = 'Live title'; });
      await baseField.evaluate((base: HTMLSelectElement, field) => { base.value = field === 'base' ? 'main' : 'release/1.4'; }, field);
    }
    await page.evaluate(() => (window as any).__releasePrTask());
    await expect(dialog).toBeHidden();
    await expect.poll(submits).toEqual([expect.objectContaining(field === 'body'
      ? { sessionId: 'session-1', body: 'Ready body' }
      : { sessionId: 'session-1', title: 'Live title', base: field === 'base' ? 'main' : 'release/1.4', body: fullDescription })]);
  });
}

test('concurrency GitHub import compares short descriptions exactly and retries a long description read', async ({ page }) => {
  const prefix = 'Shared GitHub issue description prefix. '.repeat(15).slice(0, 512);
  const issueUrl = 'https://github.com/pandacode/orbit/issues/77';
  const oldBody = `${prefix} ORIGINAL-TAIL`;
  const newBody = `${prefix} UPDATED-TAIL`;
  const oldTaskDescription = `${oldBody}\n\nGitHub issue: ${issueUrl}`;
  const shortUrl = 'https://github.com/pandacode/orbit/issues/78';
  expect(prefix.length).toBe(512);
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.view', 'board');
    localStorage.setItem('pandacode.openThread', 'session-1');
  });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const providersMarker = /const providers\s*=/;
    const switchMarker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(providersMarker);
    expect(source).toMatch(switchMarker);
    const body = source
      .replace(providersMarker, `
        sessions[1].taskStage = 'pending';
        sessions[1].resumeId = null;
        sessions[1].title = 'Long linked issue';
        sessions[1].taskDescription = ${JSON.stringify(oldTaskDescription)};
        sessions[1].issue = { kind: 'issue', number: 77, url: ${JSON.stringify(issueUrl)}, title: 'Long linked issue', state: 'OPEN', checkedAt: 0 };
        sessions[2] = { ...sessions[1], id: 'session-3', title: 'Short linked issue', taskDescription: 'Short', issue: {
          kind: 'issue', number: 78, url: ${JSON.stringify(shortUrl)}, title: 'Short linked issue', state: 'OPEN', checkedAt: 0,
        } };
        const providers =
      `)
      .replace(switchMarker, `
        if (command === 'github_issues') {
          return [{
            number: 77,
            title: 'Long linked issue',
            body: ${JSON.stringify(newBody)},
            state: 'OPEN',
            url: ${JSON.stringify(issueUrl)},
            labels: ['bug'],
            assignees: [],
            updatedAt: new Date().toISOString(),
          }, {
            number: 78, title: 'Short linked issue', body: 'Short with an update', state: 'OPEN',
            url: ${JSON.stringify(shortUrl)}, labels: [], assignees: [], updatedAt: new Date().toISOString(),
          }];
        }
        if (command === 'get_task' && args.sessionId === 'session-2' && !window.__importReadFailed) {
          window.__importReadFailed = true;
          throw new Error('Could not read the full description');
        }
        switch (command) {
      `);
    await route.fulfill({ response, body });
  });
  await page.goto('/');
  const importButton = page.locator('[data-action="board-import"]');
  await expect(importButton).toBeVisible();
  await importButton.click();
  const dialog = page.getByRole('dialog', { name: 'Import from GitHub', exact: true });
  await expect(dialog).toBeVisible();
  await expect(dialog.locator('[data-github-update="78"]')).toHaveText('Update task');
  const retry = dialog.locator('[data-issue-number="77"]').getByRole('button', { name: 'Retry check', exact: true });
  await expect(retry).toBeVisible();
  await expect(dialog.locator('[data-issue-number="77"]')).not.toContainText('On board');
  await retry.click();
  await expect(dialog.locator('[data-github-update="77"]')).toHaveText('Update task');
});

test('concurrency board hydration preserves focus on Close task details and exposes Retry on failure', async ({ page }) => {
  const fullOne = 'First board task full description. '.repeat(22) + 'FIRST-COMPLETE-TAIL';
  const fullTwo = 'Second board task full description. '.repeat(22) + 'SECOND-COMPLETE-TAIL';
  expect(fullOne.length).toBeGreaterThan(512);
  expect(fullTwo.length).toBeGreaterThan(512);
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.view', 'board');
    localStorage.setItem('pandacode.openThread', 'session-1');
  });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const providersMarker = /const providers\s*=/;
    const switchMarker = /switch\s*\(command\)\s*\{/;
    const bundledTaskRead = /invoke<Session>\(["']get_task["'], \{ sessionId: args\.sessionId \}\)|invoke\(["']get_task["'], \{ sessionId: args\.sessionId \}\)/;
    expect(source).toMatch(providersMarker);
    expect(source).toMatch(switchMarker);
    expect(source).toMatch(bundledTaskRead);
    const body = source
      .replace(bundledTaskRead, 'invoke("get_task", { sessionId: args.sessionId, bundledOpenRead: true })')
      .replace(providersMarker, `
        sessions[0].taskStage = 'review';
        sessions[0].taskDescription = ${JSON.stringify(fullOne)};
        sessions[1].taskStage = 'pending';
        sessions[1].taskDescription = ${JSON.stringify(fullTwo)};
        window.__holdBoardOne = true;
        window.__failBoardTwoOnce = true;
        const providers =
      `)
      .replace(switchMarker, `
        if (command === 'get_task' && !args.bundledOpenRead) {
          if (args.sessionId === 'session-1' && window.__holdBoardOne) {
            await new Promise(resolve => { window.__releaseBoardOne = resolve; });
          }
          if (args.sessionId === 'session-2' && window.__failBoardTwoOnce) {
            window.__failBoardTwoOnce = false;
            throw new Error('Task description store unavailable');
          }
        }
        switch (command) {
      `);
    await route.fulfill({ response, body });
  });
  await page.goto('/');
  const details = page.locator('#task-details-heading');
  const description = details.locator('.task-description');
  const closeButton = details.getByRole('button', { name: 'Close task details', exact: true });

  // (a) Focus stays on Close task details when get_task resolves.
  await page.locator('[data-action="board-open"][data-id="session-1"]').click();
  await page.waitForFunction(() => typeof (window as any).__releaseBoardOne === 'function');
  await expect(description).toHaveAttribute('aria-busy', 'true');
  await closeButton.focus();
  await expect(closeButton).toBeFocused();
  await page.evaluate(() => { (window as any).__holdBoardOne = false; (window as any).__releaseBoardOne(); });
  await expect(description).toHaveText(fullOne);
  await expect(description).not.toHaveAttribute('aria-busy');
  await expect(closeButton).toBeFocused();

  // (b) When get_task rejects, an inline error and keyboard-accessible Retry button appear; Retry loads the full description.
  await page.locator('[data-action="board-open"][data-id="session-2"]').click();
  const alert = details.getByRole('alert');
  const retry = details.getByRole('button', { name: 'Retry', exact: true });
  await expect(alert).toContainText('Task description store unavailable');
  await expect(retry).toBeVisible();
  await retry.focus();
  await expect(retry).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(description).toHaveText(fullTwo);
  await expect(description).not.toHaveAttribute('aria-busy');
  await expect(alert).toHaveCount(0);
  expect(await page.evaluate(() => Boolean(document.querySelector('#task-details-heading')?.contains(document.activeElement)))).toBe(true);
});
