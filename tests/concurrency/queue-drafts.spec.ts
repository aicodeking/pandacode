import { expect, test, type Page } from '@playwright/test';
import type { TeamSnapshot } from '../../src/architect-types';
import { prompt, live, transcript, checkRuntimeErrors, installConcurrency, selectTask, settlePaint } from '../helpers/concurrency';

checkRuntimeErrors();


test('concurrency re-reads a queue-changed snapshot after locally deleting the restart-held entry', async ({ page }) => {
  type QueueWindow = Window & {
    __addQueueFollowUp: () => Promise<void>;
    __releaseQueueRead: () => void;
    __releaseQueueTake: () => void;
    __heldQueueSnapshot: string[];
  };
  const followUp = 'Concurrent backend follow-up';
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.openThread', 'session-1');
    localStorage.setItem('pandacode.preview.queue', JSON.stringify([
      { id: 'saved', sessionId: 'session-1', position: 0, text: 'Saved before restart', attachments: [], createdAt: 1, updatedAt: 1 },
    ]));
  });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const queueList = /case ["']queue_list["']\s*:\s*result = [^;]+;/;
    const queueTake = /case ["']queue_take["']\s*:\s*\{/;
    expect(source).toMatch(queueList);
    expect(source).toMatch(queueTake);
    const body = source.replace(queueList, `$&
      if (args.sessionId === 'session-1' && window.__holdQueueRead) {
        window.__holdQueueRead = false;
        window.__heldQueueSnapshot = result.map(entry => entry.text);
        await new Promise(resolve => { window.__releaseQueueRead = resolve; });
      }`).replace(queueTake, `$&
      await new Promise(resolve => { window.__releaseQueueTake = resolve; });
    `) + `
window.__addQueueFollowUp = async () => {
  await invoke('queue_add', { sessionId: 'session-1', text: ${JSON.stringify(followUp)}, attachments: [] });
  window.__holdQueueRead = true;
  emit('queue-changed', { sessionId: 'session-1' });
};
`;
    await route.fulfill({ response, body });
  });
  await page.goto('/');
  await expect(page.locator('#composer .queue-resume')).toBeVisible({ timeout: 25_000 });
  await page.evaluate(() => (window as QueueWindow).__addQueueFollowUp());
  await expect.poll(() => page.evaluate(() => (window as QueueWindow).__heldQueueSnapshot)).toEqual(['Saved before restart', followUp]);
  const saved = page.locator('#composer .queue-row[data-queue-id="saved"]');
  await saved.getByRole('button', { name: 'Remove queued message 1' }).click();
  await saved.getByRole('button', { name: 'Delete', exact: true }).click();
  await expect(saved).toHaveCount(0);
  await page.evaluate(() => (window as QueueWindow).__releaseQueueRead());

  await expect(page.locator('#composer .queue-text')).toHaveText([followUp]);
  await expect(page.locator('#composer .queue-resume')).toHaveCount(0);
  await page.waitForFunction(() => typeof (window as QueueWindow).__releaseQueueTake === 'function');
  await page.evaluate(() => (window as QueueWindow).__releaseQueueTake());
  await expect(transcript(page)).toContainText(followUp);
});

test('concurrency keeps a backend follow-up visible after a stale queue reorder reply', async ({ page }) => {
  type QueueWindow = Window & {
    __releaseReorder: () => void;
    __addQueueFollowUp: () => Promise<void>;
    __removeSavedQueueEntries: () => Promise<void>;
  };
  const followUp = 'Concurrent backend follow-up';
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.openThread', 'session-1');
    localStorage.setItem('pandacode.preview.queue', JSON.stringify(['First saved', 'Second saved'].map((text, position) => ({
      id: 'saved-' + position, sessionId: 'session-1', position, text, attachments: [], createdAt: 1, updatedAt: 1,
    }))));
  });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const reorder = /case ["']queue_reorder["']:\s*\{[\s\S]*?result = previewQueue\(\)\.filter\([^;]+;/;
    expect(reorder.test(source), 'preview queue reorder snapshot').toBe(true);
    const body = source.replace(reorder, '$& await new Promise(resolve => { window.__releaseReorder = resolve; });') + `
window.__addQueueFollowUp = async () => {
  await invoke('queue_add', { sessionId: 'session-1', text: ${JSON.stringify(followUp)}, attachments: [] });
  emit('queue-changed', { sessionId: 'session-1' });
};
window.__removeSavedQueueEntries = async () => {
  for (const id of ['saved-0', 'saved-1']) await invoke('queue_remove', { id });
  emit('queue-changed', { sessionId: 'session-1' });
};
`;
    await route.fulfill({ response, body });
  });
  await page.goto('/');
  const composer = page.locator('#composer'), rows = composer.locator('.queue-row');
  await expect(composer.locator('.queue-resume')).toBeVisible({ timeout: 25_000 });
  await rows.first().press('Alt+ArrowDown');
  await page.waitForFunction(() => typeof (window as QueueWindow).__releaseReorder === 'function');
  await page.evaluate(() => (window as QueueWindow).__addQueueFollowUp());
  const expected = ['Second saved', 'First saved', followUp];
  await expect(rows.locator('.queue-text')).toHaveText(expected);
  await page.evaluate(() => (window as QueueWindow).__releaseReorder());
  await expect(page.locator('#queue-live')).toHaveText('Moved queued message to position 2 of 2.');
  await expect(rows.locator('.queue-text')).toHaveText(expected);
  await page.evaluate(() => (window as QueueWindow).__removeSavedQueueEntries());
  await expect(transcript(page)).toContainText(followUp);
});

test('concurrency cancels the Cmd+N Model click when switching threads during creation', async ({ page }) => {
  await installConcurrency(page, 2);
  await page.evaluate(() => { (window as any).__concurrent.holdDraftCreation = true; });
  await page.keyboard.press('ControlOrMeta+n');
  await expect(prompt(page)).toHaveAttribute('data-session-id', /^pending-draft:/);
  await page.waitForFunction(() => typeof (window as any).__concurrent.releaseDraftCreation === 'function');

  await page.locator('#model-picker-trigger').click();
  const picker = page.getByRole('dialog', { name: 'Harness and model' });
  await expect(picker).toBeHidden();
  await selectTask(page, 2, 'conversation');
  await expect(prompt(page)).toHaveAttribute('data-session-id', 'session-2');

  const profileReads = () => page.evaluate(() => (window as any).__concurrent.calls.filter((call: { command: string }) => call.command === 'architect_profiles').length as number);
  const readsBeforeRelease = await profileReads();
  await page.evaluate(() => (window as any).__concurrent.releaseDraftCreation());
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  await settlePaint(page);
  expect(await profileReads()).toBe(readsBeforeRelease);
  await expect(picker).toBeHidden();
  await expect(prompt(page)).toHaveAttribute('data-session-id', 'session-2');
});

for (const action of ['stay', 'edit', 'switch', 'close'] as const) {
  test(`concurrency By the way during Cmd+N hydration handles ${action}`, async ({ page }) => {
    await installConcurrency(page, 2);
    await page.evaluate(() => { (window as any).__concurrent.holdDraftCreation = true; });
    await page.keyboard.press('ControlOrMeta+n');
    await expect(prompt(page)).toHaveAttribute('data-session-id', /^pending-draft:/);
    await page.waitForFunction(() => typeof (window as any).__concurrent.releaseDraftCreation === 'function');
    if (action === 'switch') await prompt(page).fill('Keep the originating draft after switching');

    await page.locator('#inspector [data-action="inspector-add-tab"]').click();
    await page.getByRole('menuitem', { name: 'By the way', exact: true }).click();
    const side = page.getByRole('textbox', { name: 'Message the side thread', exact: true });
    const question = 'What happens to this side question?';
    await side.fill(question);
    await side.press('Enter');
    const nextQuestion = 'A newer side question';
    if (action === 'edit') await side.fill(nextQuestion);
    await settlePaint(page);
    const calls = (): Promise<{ command: string; mainSessionId?: string; text?: string }[]> =>
      page.evaluate(() => (window as any).__concurrent.calls);
    expect((await calls()).filter(call => call.command === 'create_session')).toHaveLength(1);

    if (action === 'switch') await selectTask(page, 2, 'conversation');
    if (action === 'close') await page.getByRole('button', { name: 'Close By the way', exact: true }).click();
    await page.evaluate(() => {
      const fixture = (window as any).__concurrent;
      fixture.holdDraftCreation = false;
      fixture.releaseDraftCreation();
    });
    await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
    await expect(prompt(page)).not.toHaveAttribute('data-session-id', /^pending-draft:/);
    const mainId = await prompt(page).getAttribute('data-session-id');
    const delivered = action === 'stay' || action === 'edit';
    if (delivered) {
      await expect(page.getByRole('log', { name: 'Side thread conversation' })).toContainText(question);
      await expect(side).toHaveValue(action === 'edit' ? nextQuestion : '');
    } else {
      await settlePaint(page);
      if (action === 'switch') expect(mainId).toBe('session-2');
      else await expect(side).toBeHidden();
    }

    const recorded = await calls();
    expect(recorded.filter(call => JSON.stringify(call).includes('pending-draft:'))).toEqual([]);
    expect(recorded.filter(call => call.command === 'create_session').slice(1).map(call => call.mainSessionId)).toEqual(delivered ? [mainId] : []);
    expect(recorded.filter(call => call.command === 'send_message').map(call => call.text)).toEqual(delivered ? [expect.stringContaining(question)] : []);
  });
}

test('concurrency By the way preserves the question for retry after Cmd+N creation fails', async ({ page }) => {
  await installConcurrency(page, 2);
  await page.evaluate(() => { (window as any).__concurrent.holdDraftCreation = true; });
  await page.keyboard.press('ControlOrMeta+n');
  await expect(prompt(page)).toHaveAttribute('data-session-id', /^pending-draft:/);
  await page.waitForFunction(() => typeof (window as any).__concurrent.releaseDraftCreation === 'function');
  const openSide = async () => {
    const tab = page.getByRole('tab', { name: 'By the way', exact: true });
    if (await tab.isVisible()) { await tab.click(); return; }
    await page.locator('#inspector [data-action="inspector-add-tab"]').click();
    await page.getByRole('menuitem', { name: 'By the way', exact: true }).click();
  };
  await openSide();
  const side = page.getByRole('textbox', { name: 'Message the side thread', exact: true });
  const question = 'Keep this side question for retry.';
  await side.fill(question);
  await side.press('Enter');
  await page.evaluate(() => {
    const fixture = (window as any).__concurrent;
    fixture.holdDraftCreation = false;
    fixture.releaseDraftCreation('Controlled task creation failed');
  });
  await expect(page.locator('#toast')).toContainText('Controlled task creation failed');
  await expect(prompt(page)).toHaveAttribute('data-session-id', 'session-1');
  await selectTask(page, 2, 'conversation');
  await openSide();
  await expect(side).toHaveValue('');
  await side.fill('A question for the other thread');
  await page.keyboard.press('ControlOrMeta+n');
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  await expect(prompt(page)).not.toHaveAttribute('data-session-id', 'session-2');
  if (!await side.isVisible()) await openSide();
  await expect(side).toHaveValue(question);
  const sends = () => page.evaluate(() => (window as any).__concurrent.calls.filter((call: any) => call.command === 'send_message'));
  expect(await sends()).toEqual([]);
  await side.press('Enter');
  await expect(page.getByRole('log', { name: 'Side thread conversation' })).toContainText(question);
  await expect(side).toHaveValue('');
  expect(await sends()).toHaveLength(1);
});
