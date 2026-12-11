import { expect, test, type Page } from '@playwright/test';
import type { TeamSnapshot } from '../../src/architect-types';
import { checkRuntimeErrors, prompt, selectTask, settlePaint } from '../helpers/concurrency';

checkRuntimeErrors();


test('concurrency board task details hydrates full descriptions for non-pending stages', async ({ page }) => {
  const fullReview = 'Review task details. '.repeat(30) + 'COMPLETE-REVIEW-TAIL';
  const fullInProgress = 'In-progress task details. '.repeat(30) + 'COMPLETE-IN-PROGRESS-TAIL';
  expect(fullReview.length).toBeGreaterThan(512);
  expect(fullInProgress.length).toBeGreaterThan(512);
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /const providers\s*=/;
    const switchMarker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    expect(source).toMatch(switchMarker);
    await route.fulfill({
      response,
      body: source
        .replace(
          marker,
          `sessions[0].taskStage = 'review'; sessions[0].taskDescription = ${JSON.stringify(fullReview)}; sessions[1].taskStage = 'in_progress'; sessions[1].taskDescription = ${JSON.stringify(fullInProgress)}; const providers =`,
        )
        .replace(switchMarker, `
          if (command === 'get_task' && window.__holdBoardTask === args.sessionId) {
            await new Promise(resolve => { (window.__releaseBoardTask ??= []).push(resolve); });
          }
          switch (command) {
        `),
    });
  });
  await page.goto('/');
  // The lazy view menu is cancelled if the initial thread opens while it loads.
  await expect(prompt(page).and(page.locator('[data-session-id="session-1"]'))).toBeEnabled();
  await page.getByRole('button', { name: /^Workspace view: / }).click();
  await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click();
  const description = page.locator('#task-details-heading .task-description');
  await page.evaluate(() => { (window as any).__holdBoardTask = 'session-1'; (window as any).__releaseBoardTask = []; });
  await page.locator('[data-action="board-open"][data-id="session-1"]').click();
  await page.waitForFunction(() => ((window as any).__releaseBoardTask?.length ?? 0) > 0);
  await expect(description).toHaveAttribute('aria-busy', 'true');
  expect(await description.textContent()).not.toContain('COMPLETE-REVIEW-TAIL');
  await page.evaluate(() => {
    (window as any).__holdBoardTask = undefined;
    for (const release of (window as any).__releaseBoardTask.splice(0)) release();
  });
  await expect(description).toHaveText(fullReview);
  await expect(description).not.toHaveAttribute('aria-busy');
  await page.locator('[data-action="board-open"][data-id="session-2"]').click();
  await expect(description).toHaveText(fullInProgress);
  await expect(description).not.toHaveAttribute('aria-busy');
});

test('concurrency board task details discard a stale read after sessions change', async ({ page }) => {
  const prefix = 'Board task description. '.repeat(24).slice(0, 512);
  const first = `${prefix} VERSION-ONE-TAIL`, second = `${prefix} VERSION-TWO-TAIL`;
  type BoardRevision = Window & { __boardReads: (() => void)[]; __updateBoardTask: () => void };
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.view', 'board');
    localStorage.setItem('pandacode.openThread', 'session-1');
    (window as BoardRevision).__boardReads = [];
  });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const providersMarker = /const providers\s*=/;
    const switchMarker = /switch\s*\(command\)\s*\{/;
    const bundledTaskRead = /invoke\(["']get_task["'], \{ sessionId: args\.sessionId \}\)/;
    expect(source).toMatch(providersMarker);
    expect(source).toMatch(switchMarker);
    expect(source).toMatch(bundledTaskRead);
    await route.fulfill({ response, body: source
      .replace(bundledTaskRead, 'invoke("get_task", { sessionId: args.sessionId, bundledOpenRead: true })')
      .replace(providersMarker, `
        sessions[1].taskStage = 'review';
        sessions[1].taskDescription = ${JSON.stringify(first)};
        window.__updateBoardTask = () => {
          Object.assign(sessions[1], { title: 'Board version two', updatedAt: sessions[1].updatedAt + 1, taskDescription: ${JSON.stringify(second)} });
          emit('sessions-changed', {});
        };
        const providers =
      `)
      .replace(switchMarker, `
        if (command === 'get_task' && args.sessionId === 'session-2' && !args.bundledOpenRead) {
          const snapshot = structuredClone(session(args.sessionId));
          await new Promise(resolve => window.__boardReads.push(resolve));
          return snapshot;
        }
        switch (command) {
      `),
    });
  });
  await page.goto('/');
  await page.locator('[data-action="board-open"][data-id="session-2"]').click();
  const details = page.locator('#task-details-heading');
  const description = details.locator('.task-description');
  await page.waitForFunction(() => (window as BoardRevision).__boardReads.length === 1);
  await expect(description).toHaveAttribute('aria-busy', 'true');
  await page.evaluate(() => (window as BoardRevision).__updateBoardTask());
  await expect(details.getByRole('heading', { name: 'Board version two' })).toBeVisible();
  await page.evaluate(() => (window as BoardRevision).__boardReads[0]());
  await settlePaint(page);
  await expect(description).toHaveText(prefix);
  await page.waitForFunction(() => (window as BoardRevision).__boardReads.length === 2);
  await page.evaluate(() => (window as BoardRevision).__boardReads[1]());
  await expect(description).toHaveText(second);
  await expect(description).not.toHaveAttribute('aria-busy');
});

test('concurrency PR dialog hydrates a long task description without clobbering user edits', async ({ page }) => {
  const fullDescription = 'Long pull request description body. '.repeat(20) + 'END-OF-PR-DESCRIPTION';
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
        switch (command) {
      `);
    await route.fulfill({ response, body });
  });
  await page.goto('/');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  await page.waitForFunction(() => Boolean((window as any).__prGithubReady));

  const openPrDialog = async () => {
    await page.locator('#branch-chip').click();
    const branchMenu = page.getByRole('dialog', { name: 'Branch and worktree', exact: true });
    await branchMenu.getByRole('menuitem', { name: /Push & open pull request/ }).click();
    return page.getByRole('dialog', { name: 'Push & open pull request', exact: true });
  };

  // Case 1: unedited #pr-body receives the full description once get_task resolves.
  await page.evaluate(() => { (window as any).__holdPrTask = true; (window as any).__releasePrTask = undefined; });
  const dialog = await openPrDialog();
  const bodyField = dialog.locator('#pr-body');
  await page.waitForFunction(() => typeof (window as any).__releasePrTask === 'function');
  expect((await bodyField.inputValue()).length).toBe(512);
  expect(await bodyField.inputValue()).not.toContain('END-OF-PR-DESCRIPTION');
  await page.evaluate(() => (window as any).__releasePrTask());
  await expect(bodyField).toHaveValue(fullDescription);
  await dialog.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(dialog).toBeHidden();

  // Case 2: typing in #pr-body before get_task resolves prevents overwriting the user's edits.
  await page.evaluate(() => { (window as any).__holdPrTask = true; (window as any).__releasePrTask = undefined; });
  const secondDialog = await openPrDialog();
  const secondBodyField = secondDialog.locator('#pr-body');
  await page.waitForFunction(() => typeof (window as any).__releasePrTask === 'function');
  await secondBodyField.fill('Custom user PR description.');
  await expect(secondBodyField).not.toHaveAttribute('aria-busy');
  await page.evaluate(() => (window as any).__releasePrTask());
  await settlePaint(page);
  await expect(secondBodyField).toHaveValue('Custom user PR description.');
});

test('concurrency PR dialog blocks failed hydration and allows retry or user edits', async ({ page }) => {
  const fullDescription = 'Early submit pull request body. '.repeat(22) + 'COMPLETE-HYDRATED-TAIL';
  const linkedIssue = { kind: 'issue', number: 42, url: 'https://github.com/pandacode/orbit/issues/42', title: 'Linked issue', state: 'OPEN', checkedAt: 0 };
  expect(fullDescription.length).toBeGreaterThan(512);
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const providersMarker = /const providers\s*=/;
    const switchMarker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(providersMarker);
    expect(source).toMatch(switchMarker);
    const body = source
      .replace(
        providersMarker,
        `sessions[0].taskDescription = ${JSON.stringify(fullDescription)}; sessions[0].issue = ${JSON.stringify(linkedIssue)}; sessions[1].taskDescription = ${JSON.stringify(fullDescription)}; sessions[1].issue = ${JSON.stringify(linkedIssue)}; const providers =`,
      )
      .replace(switchMarker, `
        if (command === 'github_status') window.__prGithubReady = true;
        if (command === 'get_task' && window.__holdPrTask === args.sessionId) {
          window.__prTaskReads = (window.__prTaskReads ?? 0) + 1;
          await new Promise((resolve, reject) => {
            window.__releasePrTask = fail => fail ? reject(new Error('Task description unavailable')) : resolve();
          });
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

  const openPrDialog = async () => {
    await page.locator('#branch-chip').click();
    const branchMenu = page.getByRole('dialog', { name: 'Branch and worktree', exact: true });
    await branchMenu.getByRole('menuitem', { name: /Push & open pull request/ }).click();
    return page.getByRole('dialog', { name: 'Push & open pull request', exact: true });
  };
  const submits = () => page.evaluate(() => ((window as any).__prSubmits ?? []) as { sessionId: string; title: string; body: string; base: string }[]);

  // An early submit waits for hydration and offers to retry when the read fails.
  await page.evaluate(() => { (window as any).__holdPrTask = 'session-1'; (window as any).__releasePrTask = undefined; });
  const dialog = await openPrDialog();
  const bodyField = dialog.locator('#pr-body');
  await page.waitForFunction(() => typeof (window as any).__releasePrTask === 'function');
  await expect(bodyField).toHaveAttribute('aria-busy', 'true');
  expect(await bodyField.inputValue()).not.toContain('COMPLETE-HYDRATED-TAIL');
  expect(await bodyField.inputValue()).toContain('Closes #42');
  const submit = dialog.getByRole('button', { name: 'Push & open pull request', exact: true });
  const hydrationError = dialog.locator('.github-pr-error');
  await submit.click();
  await settlePaint(page);
  expect(await submits()).toEqual([]);
  await page.evaluate(() => (window as any).__releasePrTask(true));
  await expect(dialog).toBeVisible();
  await expect(hydrationError).toBeVisible();
  await expect(hydrationError).toContainText('Could not load the full task description');
  await expect(bodyField).not.toHaveAttribute('aria-busy');
  expect(await submits()).toEqual([]);
  await submit.click();
  await expect(bodyField).toHaveAttribute('aria-busy', 'true');
  await page.waitForFunction(() => (window as any).__prTaskReads === 2);
  await page.evaluate(() => (window as any).__releasePrTask());
  await expect(dialog).toBeHidden();
  await expect.poll(submits).toEqual([expect.objectContaining({
    sessionId: 'session-1',
    body: `${fullDescription}\n\nCloses #42`,
  })]);

  // If hydration already failed, the first submit shows the error. Editing clears it and submits the edit.
  await selectTask(page, 2, 'conversation');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-2');
  await page.evaluate(() => { (window as any).__holdPrTask = 'session-2'; (window as any).__releasePrTask = undefined; });
  const secondDialog = await openPrDialog();
  const secondBodyField = secondDialog.locator('#pr-body');
  await page.waitForFunction(() => typeof (window as any).__releasePrTask === 'function');
  await expect(secondBodyField).toHaveAttribute('aria-busy', 'true');
  await page.evaluate(() => (window as any).__releasePrTask(true));
  await expect(secondBodyField).not.toHaveAttribute('aria-busy');
  const secondSubmit = secondDialog.getByRole('button', { name: 'Push & open pull request', exact: true });
  const secondError = secondDialog.locator('.github-pr-error');
  await secondSubmit.click();
  await expect(secondError).toBeVisible();
  await expect(secondError).toContainText('Could not load the full task description');
  expect(await submits()).toHaveLength(1);
  await secondBodyField.fill('Edited PR body after hydration failed.');
  await expect(secondError).toBeHidden();
  await secondSubmit.click();
  await expect(secondDialog).toBeHidden();
  await expect.poll(submits).toHaveLength(2);
  expect((await submits())[1]).toMatchObject({
    sessionId: 'session-2',
    body: 'Edited PR body after hydration failed.',
  });
  expect(await page.evaluate(() => (window as any).__prTaskReads)).toBe(3);
});
