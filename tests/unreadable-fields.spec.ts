import { expect, test, type Page } from '@playwright/test';

// ?unreadable (src/preview.ts) adds a task whose saved title and worktree path could not be read, in a project
// whose path could not be read, with one saved subagent row whose name and status could not be read. As in
// native's display decoder (src-tauri/src/storage/display.rs), each listing row keeps a placeholder and names
// the fields in `unreadableFields`; src/main.ts refuses what it cannot do for such a row.
const REFUSAL = 'The saved task settings must be readable before opening a side thread.';
const NOTE = 'Cannot send while saved task fields are unreadable: title, worktreePath.';
const row = (page: Page, id = 'unreadable-task') => page.locator(`#navigation .task-item[data-id="${id}"]`);
const prompt = (page: Page) => page.getByRole('textbox', { name: 'Message your coding agent', exact: true });
const transcript = (page: Page) => page.getByRole('log', { name: 'Conversation', exact: true });
const menu = (page: Page) => page.getByRole('dialog', { name: 'Task actions', exact: true });
const copyPath = (page: Page) => menu(page).getByRole('menuitem', { name: 'Copy project path', exact: true });
const taskActions = (page: Page) => page.getByRole('button', { name: 'Task actions', exact: true });
const reveal = /^(Reveal in Finder|Show in Explorer|Open folder)$/;

async function open(page: Page): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /switch \(command\) \{/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, '(window.__unreadableCalls ??= []).push({ command, args: structuredClone(args) });\n      switch (command) {') });
  });
  await page.goto('/?unreadable');
  await expect(page.locator('.task-item.selected')).toHaveCount(1);
}
const calls = (page: Page, command: string): Promise<Record<string, unknown>[]> =>
  page.evaluate(command => ((window as any).__unreadableCalls ?? []).filter((call: any) => call.command === command).map((call: any) => call.args), command);
async function openDamaged(page: Page): Promise<void> {
  await open(page);
  await row(page).click();
  await expect(prompt(page)).toHaveAttribute('data-session-id', 'unreadable-task');
  await expect(prompt(page)).toBeEnabled();
}
/** The sidebar draws no project heading today, so a stand-in row drives the real right-click handler
 *  (thread-order.ts opens the project menu for a `.folder-row`'s `.folder-heading`), as web-bridge.spec.ts does. */
async function projectMenuLabels(page: Page, projectId: string): Promise<string[]> {
  const dialog = page.getByRole('dialog', { name: 'Project actions', exact: true });
  await expect(async () => {
    await page.evaluate(id => {
      document.querySelector('[data-test-row]')?.remove();
      const row = document.createElement('div');
      row.className = 'folder-row';
      row.dataset.testRow = '';
      row.innerHTML = `<button type="button" class="folder-heading" data-project="${id}">Project</button>`;
      document.querySelector('#navigation')!.prepend(row);
      const heading = row.querySelector('.folder-heading')!, box = heading.getBoundingClientRect();
      heading.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: box.left + 4, clientY: box.top + 4 }));
    }, projectId);
    await expect(dialog).toBeVisible({ timeout: 2_000 });
  }).toPass({ timeout: 12_000 });
  const labels = (await dialog.getByRole('menuitem').allTextContents()).map(label => label.trim());
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  return labels;
}

test.describe('unreadable saved fields', () => {
  test('a task whose saved title and worktree path are unreadable stays listed and names the fields', async ({ page }) => {
    await open(page);
    await expect(row(page)).toHaveCount(1);
    await expect(row(page)).toBeVisible();
    // The placeholder title is what native's display decoder sends for an unreadable column.
    await expect(row(page).locator('.task-title')).toHaveText('Unavailable');
    await expect(row(page)).toHaveAttribute('title', /Unreadable saved fields: title, worktreePath/);
    await expect(row(page, 'session-1')).not.toHaveAttribute('title', /Unreadable saved fields/);
    // It opens like any other task.
    await row(page).click();
    await expect(prompt(page)).toHaveAttribute('data-session-id', 'unreadable-task');
    await expect(row(page)).toHaveAttribute('aria-current', 'page');
  });

  test('Copy project path is disabled in the header menu and absent from the row menu; an unreadable project path has no Reveal', async ({ page }) => {
    await openDamaged(page);
    await taskActions(page).click();
    await expect(copyPath(page)).toBeDisabled();
    await expect(menu(page).getByRole('menuitem', { name: 'Delete task…', exact: true })).toBeEnabled();
    await page.keyboard.press('Escape');
    await expect(menu(page)).toBeHidden();
    // The row's … button takes the pointer over its right edge once the row is hovered.
    await row(page).hover();
    await page.locator('#task-row-unreadable-task .task-more').click();
    await expect(menu(page).getByRole('menuitem', { name: 'Copy task ID', exact: true })).toBeVisible();
    await expect(menu(page).getByRole('menuitem', { name: /^Copy (project|worktree) path$/ })).toHaveCount(0);
    await page.keyboard.press('Escape');
    await expect(menu(page)).toBeHidden();
    // A task whose fields are readable still offers its project path.
    await row(page, 'session-1').click();
    await expect(prompt(page)).toHaveAttribute('data-session-id', 'session-1');
    await taskActions(page).click();
    await expect(copyPath(page)).toBeEnabled();
    await page.keyboard.press('Escape');
    await expect(menu(page)).toBeHidden();
    // The project menu offers Reveal for a readable path and not for the damaged project.
    expect((await projectMenuLabels(page, 'project-1')).some(label => reveal.test(label))).toBe(true);
    const damaged = await projectMenuLabels(page, 'unreadable-project');
    expect(damaged.some(label => reveal.test(label))).toBe(false);
    expect(damaged).toEqual(['New task', 'Collapse other projects', 'Remove project…']);
  });

  test('sending names the unreadable fields in a composer note and does not send', async ({ page }) => {
    await openDamaged(page);
    await prompt(page).fill('Try to send this.');
    await prompt(page).press('Enter');
    await expect(page.locator('#composer-area .composer-inline-note')).toHaveText(NOTE);
    // The draft stays for a deliberate retry on a readable task.
    await expect(prompt(page)).toHaveValue('Try to send this.');
    expect(await calls(page, 'send_message')).toEqual([]);
    expect(await calls(page, 'queue_add')).toEqual([]);
    await expect(transcript(page)).not.toContainText('Try to send this.');
    await expect(row(page, 'unreadable-task').locator('.task-indicator')).not.toHaveAttribute('aria-label', /Working/);
  });

  test('a side thread is refused while the task settings are unreadable', async ({ page }) => {
    await openDamaged(page);
    await prompt(page).fill('/btw what does the index cost?');
    await prompt(page).press('Enter');
    await expect(page.locator('#toast')).toContainText(REFUSAL);
    // Nothing was created or sent on the side, and the panel did not open.
    await expect(prompt(page)).toHaveValue('/btw what does the index cost?');
    await expect(page.locator('#inspector-title')).not.toHaveText('By the way');
    for (const command of ['send_message', 'create_session', 'fork_session_at_message', 'queue_add']) expect(await calls(page, command), command).toEqual([]);
    expect(await page.evaluate(() => document.querySelectorAll('.task-item[data-id^="btw"], .task-item[title^="BTW:"]').length)).toBe(0);
  });

  test('an unreadable subagent row stays listed as stopped, and decode() repairs or drops damaged rows', async ({ page }) => {
    await openDamaged(page);
    await page.locator('#agents-toggle').click();
    const panel = page.getByRole('region', { name: 'Subagents', exact: true });
    const agent = panel.locator('button[data-subagent-id="unreadable-agent"]');
    await expect(agent).toContainText('Unavailable');
    await expect(agent).toHaveAttribute('data-status', 'stopped');
    await expect(agent.locator('.subagent-row-status')).toHaveText('Stopped');
    await agent.click();
    await expect(panel.locator('.subagent-detail-status')).toHaveText('Stopped');
    await expect(panel.locator('.subagent-response')).toContainText('Checked the index before its snapshot was damaged.');
    // The decoder itself. (A Node test cannot import src/subagents.ts: it imports CSS and extensionless
    // modules, so the cases run here against the same module the app loaded.)
    const decoded = await page.evaluate(async () => {
      const { decode } = await import('/src/subagents.ts');
      return {
        status: decode({ id: 'a', name: 'A', status: 'unreadable' })?.status,
        name: decode({ id: 'b', status: 'running' })?.name,
        response: decode({ id: 'c', name: 'C', status: 'completed' })?.response,
        noId: decode({ name: 'no id', status: 'running' }) === undefined,
        notAnObject: decode(null) === undefined && decode('row') === undefined,
      };
    });
    expect(decoded).toEqual({ status: 'stopped', name: 'Unreadable agent', response: '', noId: true, notAnObject: true });
  });
});
