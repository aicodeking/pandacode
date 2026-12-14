import { expect, test, type Page } from '@playwright/test';
import {
  type BootWindow,
  type CallWindow,
  type OpenThreadWindow,
  heldNewTask,
  promptSession,
  recordCalls,
  sent,
  startHeldDraft,
} from './boot-speed/helpers';

const THREAD_READS = ['open_thread', 'get_messages', 'get_task', 'architect_get'];

const appCalls = (page: Page) => page.evaluate(() => (window as CallWindow).__appCalls ?? []);
const clearCalls = (page: Page) => page.evaluate(() => { (window as CallWindow).__appCalls = []; });

async function settleFrames(page: Page, count = 2): Promise<void> {
  await page.evaluate(target => new Promise<void>(resolve => {
    let seen = 0;
    const step = () => { if (++seen >= target) resolve(); else requestAnimationFrame(step); };
    requestAnimationFrame(step);
  }), count);
}

test('Cmd+N and New task open fresh drafts with no open_thread IPC and keep Send enabled once text is typed', async ({ page }) => {
  await recordCalls(page, 'session-1');
  await page.goto('/');
  const prompt = page.locator('#prompt');
  const send = page.getByRole('button', { name: 'Send message', exact: true });
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 10_000 });
  await expect(prompt).toHaveAttribute('data-session-id', 'session-1');
  await expect(prompt).toBeEnabled();
  await expect(prompt).toHaveAttribute('spellcheck', 'false');
  await expect(prompt).toHaveAttribute('autocorrect', 'off');
  await expect(prompt).toHaveAttribute('autocapitalize', 'off');
  await settleFrames(page);

  // 1. ⌘N creates and opens a fresh draft with zero open_thread / split thread reads.
  await clearCalls(page);
  await page.keyboard.press('ControlOrMeta+n');
  await expect(prompt).toHaveAttribute('data-session-id', /^(?!pending-draft:|session-1$).+/);
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  const firstDraftId = await promptSession(page);
  expect(firstDraftId).toBeTruthy();

  await page.keyboard.type('draft from shortcut');
  await expect(prompt).toHaveValue('draft from shortcut');
  await expect(send).toBeEnabled();
  await settleFrames(page);

  const shortcutCalls = await appCalls(page);
  expect(shortcutCalls.filter(cmd => cmd === 'create_session')).toHaveLength(1);
  expect(shortcutCalls.filter(cmd => THREAD_READS.includes(cmd)), '⌘N makes no open_thread or split read').toEqual([]);

  // 2. Clicking New task from a typed draft starts another fresh draft with zero open_thread calls and sends immediately.
  await clearCalls(page);
  await page.locator('.sidebar-actions .new-task-button').click();
  await expect(prompt).toHaveAttribute('data-session-id', new RegExp(`^(?!pending-draft:|session-1$|${firstDraftId}$).+`));
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  const secondDraftId = await promptSession(page);

  await page.keyboard.type('ship without open_thread');
  await expect(prompt).toHaveValue('ship without open_thread');
  await expect(send).toBeEnabled();
  await settleFrames(page);

  const buttonCalls = await appCalls(page);
  expect(buttonCalls.filter(cmd => cmd === 'create_session')).toHaveLength(1);
  expect(buttonCalls.filter(cmd => THREAD_READS.includes(cmd)), 'New task button makes no open_thread or split read').toEqual([]);

  await page.keyboard.press('Enter');
  await expect.poll(async () => (await appCalls(page)).includes('send_message')).toBe(true);
  expect((await appCalls(page)).filter(cmd => cmd === 'open_thread')).toEqual([]);

  // 3. Opening a real uncached thread still reads via open_thread once.
  await clearCalls(page);
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  await expect(prompt).toHaveAttribute('data-session-id', 'session-2');
  await expect.poll(async () => (await appCalls(page)).filter(cmd => cmd === 'open_thread')).toEqual(['open_thread']);
  expect(secondDraftId).not.toBe('session-2');

  await page.evaluate(() => window.dispatchEvent(new Event('pandacode:memory-shed')));
  await clearCalls(page);
  await page.locator('#navigation .task-item[data-id="session-1"]').click();
  await expect(prompt).toHaveAttribute('data-session-id', 'session-1');
  const messages = page.locator('#transcript .message');
  await expect(messages).toHaveCount(3);
  await expect(messages).toContainText([
    'Search feels a little slow.',
    'I’ll trace how the search input updates the results',
    'The input was rebuilding the search index on every keystroke.',
  ]);
  expect((await appCalls(page)).filter(cmd => cmd === 'open_thread')).toEqual(['open_thread']);
});

test('a held create_session preserves the live prompt and enables Send without calling open_thread', async ({ page }) => {
  await recordCalls(page, 'session-1');
  await heldNewTask(page);
  const prompt = page.locator('#prompt');
  const previousPrompt = await prompt.elementHandle();
  const previousForm = await page.locator('#composer').elementHandle();
  await clearCalls(page);
  await startHeldDraft(page);

  await expect(prompt).toBeFocused();
  await expect(prompt).toHaveValue('');
  expect(await prompt.evaluate((node, original) => node === original, previousPrompt)).toBe(true);
  expect(await page.locator('#composer').evaluate((node, original) => node === original, previousForm)).toBe(true);
  const send = page.getByRole('button', { name: 'Send message', exact: true });
  const originalPrompt = await prompt.elementHandle();
  await page.keyboard.type('typed before create_session settles');
  await expect(prompt).toHaveValue('typed before create_session settles');
  await originalPrompt.evaluate(field => {
    (field as HTMLTextAreaElement).setSelectionRange(6, 12, 'backward');
  });

  // Arm __holdOpenThread so any open_thread call would hang and leave Send disabled.
  await page.evaluate(() => {
    const w = window as BootWindow & OpenThreadWindow;
    w.__holdOpenThread = true;
    w.__releaseDraft!();
  });

  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  await expect(prompt).toBeFocused();
  await expect(send).toBeEnabled();
  expect(await prompt.evaluate((node, original) => {
    const field = node as HTMLTextAreaElement;
    return { sameNode: node === original, start: field.selectionStart, end: field.selectionEnd, direction: field.selectionDirection };
  }, originalPrompt)).toEqual({ sameNode: true, start: 6, end: 12, direction: 'backward' });
  await page.keyboard.type('while');
  await expect(prompt).toHaveValue('typed while create_session settles');
  await settleFrames(page);

  const calls = await appCalls(page);
  expect(calls.filter(cmd => THREAD_READS.includes(cmd))).toEqual([]);
  expect(await page.evaluate(() => typeof (window as OpenThreadWindow).__releaseOpenThread)).toBe('undefined');

  await send.click();
  const createdId = await promptSession(page);
  await expect.poll(() => sent(page)).toEqual([{ sessionId: createdId, text: 'typed while create_session settles' }]);
});
