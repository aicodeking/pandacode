import { expect, test, type Page } from '@playwright/test';
import { type OpenThreadWindow, holdOpenThread } from './helpers';

test('project board opens a long task description on demand after a thread switch', async ({ page }) => {
  const description = '🔍'.repeat(512) + ' Keep this final requirement.';
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled();
  const taskId = await page.evaluate(async description => {
    const { invoke } = await import('/src/preview.ts');
    const task = await invoke<{ id: string }>('create_board_task', {
      projectId: 'project-1', provider: 'claude', model: 'sonnet', mode: 'full', title: 'Long board description', description,
    });
    (window as Window & { __previewEmit: (name: string, value: unknown) => void }).__previewEmit('sessions-changed', {});
    return task.id;
  }, description);
  await page.getByRole('button', { name: /^Workspace view: / }).click();
  await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click();
  const card = page.getByRole('button', { name: 'Open task: Long board description', exact: true });
  await card.click();
  await page.getByRole('button', { name: 'Open task: Make search feel instant', exact: true }).click();
  await card.click();
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', taskId);
  await expect(page.locator('#task-details-heading .task-description')).toHaveText(description);
  await page.getByRole('button', { name: 'Edit task details', exact: true }).click();
  await expect(page.locator('#board-task-description')).toHaveValue(description);
  await page.getByRole('button', { name: 'Cancel', exact: true }).click();
  await page.getByRole('button', { name: 'Open task: Make search feel instant', exact: true }).click();
  await card.click();
  await page.getByRole('region', { name: 'Task details', exact: true }).getByRole('button', { name: 'Start task', exact: true }).click();
  await expect(page.locator('#transcript .user-message')).toContainText('Keep this final requirement.');
});

const savedImageIds = Array.from({ length: 17 }, (_, i) => `00000000-0000-4000-8000-${String(i + 1).padStart(12, '0')}`);
type ImageWindow = Window & { __imageReads: string[]; __holdImageRead?: string; __releaseImageRead?: () => void };
async function openSavedImages(page: Page): Promise<void> {
  const content = 'Saved images' + savedImageIds.map((id, i) => `\n\nAttached image: saved-${i + 1}.png (1 × 1)\nImage ID: ${id}`).join('');
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const body = source.replace(/case ["']get_messages["']\s*:\s*\{/, `$&
      if (args.sessionId === "session-1") messages["session-1"][0].content = ${JSON.stringify(content)};`)
      .replace(/case ["']prompt_image["']\s*:/, `$&
        (window.__imageReads ??= []).push(args.id);
        if (window.__holdImageRead === args.id) await new Promise(resolve => { window.__releaseImageRead = resolve; });`);
    await route.fulfill({ response, body });
  });
  await page.goto('/');
  await expect(page.locator('#transcript img[data-prompt-image]:visible')).toHaveCount(savedImageIds.length);
  await expect(page.getByRole('button', { name: 'Send message', exact: true })).toBeEnabled();
}
const imageReads = (page: Page) => page.evaluate(() => (window as ImageWindow).__imageReads);
const firstSavedImage = (page: Page) => page.getByRole('button', { name: 'Open saved-1.png', exact: true });
const threadRow = (page: Page, id: string) => page.locator(`#navigation .task-item[data-id="${id}"]`);

test('a sent image evicted from the cache opens from the capture registry', async ({ page }) => {
  await openSavedImages(page);
  expect((await imageReads(page)).slice(-17)).toEqual(savedImageIds);
  await firstSavedImage(page).click();
  const dialog = page.getByRole('dialog', { name: 'saved-1.png', exact: true });
  await expect(dialog.locator('img.message-attachment-image')).toBeVisible();
  expect((await imageReads(page)).at(-1)).toBe(savedImageIds[0]);
});

test('an evicted image lookup cannot open a dialog over a different thread', async ({ page }) => {
  await openSavedImages(page);
  await page.evaluate(id => { (window as ImageWindow).__holdImageRead = id; }, savedImageIds[0]);
  await firstSavedImage(page).click();
  await page.waitForFunction(() => typeof (window as ImageWindow).__releaseImageRead === 'function');
  await threadRow(page, 'session-2').click();
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-2');
  await page.evaluate(() => new Promise<void>(resolve => {
    (window as ImageWindow).__releaseImageRead!();
    requestAnimationFrame(() => resolve());
  }));
  await expect(page.locator('#dialog[open]')).toHaveCount(0);
});

test('a delayed evicted image cannot replace Go to anything in the same thread', async ({ page }) => {
  await openSavedImages(page);
  await page.evaluate(id => { (window as ImageWindow).__holdImageRead = id; }, savedImageIds[0]);
  await firstSavedImage(page).click();
  await page.waitForFunction(() => typeof (window as ImageWindow).__releaseImageRead === 'function');
  await page.keyboard.press('ControlOrMeta+k');
  const palette = page.getByRole('dialog', { name: 'Go to anything', exact: true });
  await expect(palette).toBeVisible();
  await page.evaluate(() => new Promise<void>(resolve => {
    (window as ImageWindow).__releaseImageRead!();
    requestAnimationFrame(() => resolve());
  }));
  await expect(palette).toBeVisible();
  await expect(palette.locator('#command-query')).toBeFocused();
});

test('redrawing and reopening a 17-image thread reuses its mounted and cached thumbnails', async ({ page }) => {
  await openSavedImages(page);
  const before = await imageReads(page);
  expect(before).toEqual(savedImageIds);
  await threadRow(page, 'session-1').click();
  await expect(page.locator('#transcript img[data-prompt-image]:visible')).toHaveCount(savedImageIds.length);
  expect(await imageReads(page), 'all thumbnails are still mounted during a redraw').toEqual(before);
  for (const id of ['session-2', 'session-1']) {
    await threadRow(page, id).click();
    await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', id);
    await expect(page.getByRole('button', { name: 'Send message', exact: true })).toBeEnabled();
  }
  await expect(page.locator('#transcript img[data-prompt-image]:visible')).toHaveCount(savedImageIds.length);
  // Only the evicted image may need a fresh read when the old rows are no longer mounted.
  const extra = (await imageReads(page)).slice(before.length);
  expect(extra.length).toBeLessThanOrEqual(1);
  if (extra.length) expect(extra[0]).toBe(savedImageIds[0]);
});

test('large change summaries in three remembered pages evict the least recently opened page', async ({ page }) => {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const body = holdOpenThread(await response.text()).replace(/case ["']get_messages["']\s*:\s*\{/, `$&
      if (['session-1', 'session-2', 'session-3'].includes(args.sessionId)) {
        const sessionId = args.sessionId;
        result = { messages: [
          { id: 101, sessionId, createdAt: 1, role: 'user', content: 'Saved prompt for ' + sessionId },
          { id: 102, sessionId, createdAt: 2, role: 'changes', content: '', turnChanges: {
            id: sessionId, files: [], additions: 0, deletions: 0, truncated: false, concurrent: false, error: 'x'.repeat(180000)
          } }
        ], hasOlder: false };
        break;
      }`);
    await route.fulfill({ response, body });
  });
  await page.goto('/');
  const hold = (id: string) => page.evaluate(id => {
    const w = window as OpenThreadWindow;
    w.__holdOpenThread = id;
    delete w.__releaseOpenThread;
  }, id);
  const resume = () => page.evaluate(() => {
    const w = window as OpenThreadWindow;
    delete w.__holdOpenThread;
    w.__releaseOpenThread!();
  });
  const savedPrompt = (id: string) => page.locator('#transcript').getByText('Saved prompt for ' + id, { exact: true });
  await expect(savedPrompt('session-1')).toBeVisible();
  for (const id of ['session-2', 'session-3']) {
    await threadRow(page, id).click();
    await expect(savedPrompt(id)).toBeVisible();
  }
  await hold('session-2');
  await threadRow(page, 'session-2').click();
  await page.waitForFunction(() => typeof (window as OpenThreadWindow).__releaseOpenThread === 'function');
  await expect(savedPrompt('session-2')).toBeVisible();
  await resume();
  // At 180k each, two pages fit the aggregate budget and the oldest of the three must reload.
  await hold('session-1');
  await threadRow(page, 'session-1').click();
  await page.waitForFunction(() => typeof (window as OpenThreadWindow).__releaseOpenThread === 'function');
  await expect(page.getByText('Loading conversation…', { exact: true })).toBeVisible();
  await expect(savedPrompt('session-1')).toHaveCount(0);
  await resume();
  await expect(savedPrompt('session-1')).toBeVisible();
});
