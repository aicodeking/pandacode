import { expect, test, type Page } from '@playwright/test';

// Auto-settle (opt-in) settles a task whose linked pull request turns merged, and with the
// second opt-in removes its worktree. The worktree goes only once the task is settled: a settle
// the native guards refuse (a running agent, an active team) must leave the checkout alone.
const calls = (page: Page): Promise<{ command: string; args: Record<string, unknown> }[]> =>
  page.evaluate(() => (window as any).__autoSettleCalls ?? []);

async function open(page: Page, refuseSettle: boolean, failRemoval: string | false = false): Promise<void> {
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.github', 'on');
    localStorage.setItem('pandacode.autoSettleMerged', 'true');
    localStorage.setItem('pandacode.autoSettleRemoveWorktree', 'true');
  });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    const hook = `
      if (!window.__autoSettleSeeded) {
        window.__autoSettleSeeded = true;
        worktreeGit.set('/Users/you/Projects/orbit-worktrees/merged', { branch: 'pandacode/merged', isRepo: true, files: [] });
        Object.assign(sessions.find(task => task.id === 'session-1'), { worktreePath: '/Users/you/Projects/orbit-worktrees/merged', worktreeBranch: 'pandacode/merged', pullRequest: { kind: 'pull', number: 7, title: 'Cache the search index', state: 'open', url: 'https://github.com/orbit-labs/orbit/pull/7', checkedAt: 0 } });
      }
      if (['github_refresh_links', 'set_task_stage', 'worktree_status', 'remove_worktree'].includes(command)) (window.__autoSettleCalls ??= []).push({ command, args: structuredClone(args) });
      if (command === 'github_refresh_links') return [{ sessionId: 'session-1', link: { kind: 'pull', number: 7, title: 'Cache the search index', state: 'merged', url: 'https://github.com/orbit-labs/orbit/pull/7', checkedAt: Date.now() } }];
      if (command === 'set_task_stage' && ${refuseSettle}) throw new Error('An agent team is still working on this task.');
      if (command === 'worktree_status') return { exists: true, branch: 'pandacode/merged', changes: 0, clean: true, hasUpstream: true, ahead: 0, merged: true };
      if (command === 'remove_worktree' && ${JSON.stringify(failRemoval)}) throw new Error(${JSON.stringify(failRemoval)});
      if (command === 'remove_worktree') return { removed: true, branch: 'pandacode/merged', branchDeleted: true, note: '' };
    `;
    await route.fulfill({ response, body: `${source.replace(marker, `${hook}\nswitch (command) {`)}\nwindow.__pandacodePreviewUrl = import.meta.url;\n` });
  });
  await page.goto('/');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  // A window focus refreshes linked states once GitHub reports the project connected.
  await expect.poll(async () => {
    await page.evaluate(() => window.dispatchEvent(new Event('focus')));
    return (await calls(page)).some(call => call.command === 'github_refresh_links');
  }, { timeout: 15_000 }).toBe(true);
}

test('a refused auto-settle keeps the worktree and its branch', async ({ page }) => {
  await open(page, true);
  await expect.poll(async () => (await calls(page)).filter(call => call.command === 'set_task_stage').length).toBe(1);
  expect((await calls(page)).find(call => call.command === 'set_task_stage')!.args).toMatchObject({ sessionId: 'session-1', stage: 'completed' });
  // Give any stray follow-up a moment to show up before asserting it never came.
  await page.waitForTimeout(300);
  const commands = (await calls(page)).map(call => call.command);
  expect(commands).not.toContain('remove_worktree');
  expect(commands).not.toContain('worktree_status');
  await expect(page.locator('#toast')).not.toContainText('task settled');
});

test('an accepted auto-settle removes the clean, merged worktree only after settling', async ({ page }) => {
  await open(page, false);
  await expect.poll(async () => (await calls(page)).some(call => call.command === 'remove_worktree')).toBe(true);
  const commands = (await calls(page)).map(call => call.command).filter(command => command !== 'github_refresh_links');
  expect(commands).toEqual(['set_task_stage', 'worktree_status', 'remove_worktree']);
  expect((await calls(page)).find(call => call.command === 'remove_worktree')!.args).toMatchObject({ sessionId: 'session-1', deleteBranch: true, attended: true });
  await expect(page.locator('#toast')).toContainText('#7 merged — task settled · worktree removed');
});

test('a failed worktree removal after an auto-settle is named in the settle toast', async ({ page }) => {
  await open(page, false, 'The worktree is locked.');
  await expect.poll(async () => (await calls(page)).some(call => call.command === 'remove_worktree')).toBe(true);
  const toast = page.locator('#toast');
  await expect(toast).toContainText('#7 merged — task settled. Couldn’t remove the worktree: The worktree is locked.');
  await expect(toast).not.toContainText('worktree removed');
});

test('a long multi-line removal error is trimmed to its first line without the Refused prefix', async ({ page }) => {
  await open(page, false, `Refused: ${'x'.repeat(300)}\nsecond line of stderr`);
  await expect.poll(async () => (await calls(page)).some(call => call.command === 'remove_worktree')).toBe(true);
  const text = page.locator('#toast .toast-text');
  await expect(text).toHaveText(`#7 merged — task settled. Couldn’t remove the worktree: ${'x'.repeat(160)}`);
  await expect(text).not.toContainText('Refused');
  await expect(text).not.toContainText('second line');
  await expect(page.locator('#toast')).toHaveAttribute('data-warn', '');
});

test('Retry on the settle toast runs the same worktree removal again', async ({ page }) => {
  await open(page, false, 'The worktree is locked.');
  const removals = async () => (await calls(page)).filter(call => call.command === 'remove_worktree');
  await expect.poll(async () => (await removals()).length).toBe(1);
  const toast = page.locator('#toast');
  await expect(toast).toContainText('Couldn’t remove the worktree: The worktree is locked.');
  await toast.getByRole('button', { name: 'Retry' }).click();
  await expect.poll(async () => (await removals()).length).toBe(2);
  const [first, second] = await removals();
  expect(second.args).toEqual(first.args);
  await expect(toast.locator('.toast-text')).toHaveText('Couldn’t remove the worktree: The worktree is locked.');
  await expect(toast.getByRole('button', { name: 'Retry' })).toBeVisible();
});
