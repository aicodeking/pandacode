import { expect, test } from '@playwright/test';
import { type BootWindow, sent, heldNewTask, promptSession, startHeldDraft } from './helpers';

for (const importFirst of [true, false]) {
  test(`Enter during Cmd+N sends the image when ${importFirst ? 'import' : 'creation'} finishes first`, async ({ page }) => {
    await heldNewTask(page);
    await startHeldDraft(page);
    const prompt = page.locator('#prompt');
    await prompt.fill('Send this image.');
    await page.evaluate(() => {
      (window as BootWindow).__holdImageImport = true;
      window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/preview/racing-image.png'] }));
    });
    await page.waitForFunction(() => typeof (window as BootWindow).__releaseImageImport === 'function');
    await prompt.press('Enter');
    const finishImport = () => page.evaluate(() => (window as BootWindow).__releaseImageImport!());
    const finishCreation = () => page.evaluate(() => (window as BootWindow).__releaseDraft!());
    if (importFirst) {
      await finishImport();
      await expect(page.locator('#attachments .prompt-chip-image')).toContainText('racing-image.png');
      await finishCreation();
    } else {
      await finishCreation();
      await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
      await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
      await finishImport();
    }
    await expect.poll(() => sent(page)).toEqual([{ sessionId: expect.not.stringMatching(/^pending-draft:/), text: expect.stringContaining('Attached image: racing-image.png') }]);
    const imageIds = await page.evaluate(() => (window as Window & { __sentImageIds: string[] }).__sentImageIds);
    expect(imageIds).toHaveLength(1);
    expect((await sent(page))[0].text).toContain(`Image ID: ${imageIds[0]}`);
    await expect(page.locator('#attachments .prompt-chip-image')).toHaveCount(0);
  });
}

test('Cmd+N sends the captured image and leaves an import started after Enter in the draft', async ({ page }) => {
  await heldNewTask(page);
  await startHeldDraft(page);
  const prompt = page.locator('#prompt');
  await prompt.fill('Send the first image.');
  await page.evaluate(() => {
    (window as BootWindow).__holdImageImport = true;
    window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/preview/first.png'] }));
  });
  await page.waitForFunction(() => typeof (window as BootWindow).__releaseImageImport === 'function');
  await prompt.press('Enter');
  const firstImport = await page.evaluateHandle(() => (window as BootWindow).__releaseImageImport!);
  await page.evaluate(() => {
    delete (window as BootWindow).__releaseImageImport;
    window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/preview/after-enter.png'] }));
  });
  await page.waitForFunction(() => typeof (window as BootWindow).__releaseImageImport === 'function');
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  await firstImport.evaluate(release => release());
  await expect.poll(() => sent(page)).toEqual([{ sessionId: await promptSession(page), text: expect.stringContaining('Attached image: first.png') }]);
  expect((await sent(page))[0].text).not.toContain('after-enter.png');
  expect(await page.evaluate(() => (window as Window & { __sentImageIds: string[] }).__sentImageIds)).toHaveLength(1);

  await page.evaluate(() => (window as BootWindow).__releaseImageImport!());
  const images = page.locator('#attachments .prompt-chip-image');
  await expect(images).toHaveCount(1);
  await expect(images).toContainText('after-enter.png');
  expect(await sent(page)).toHaveLength(1);
});

test('Cmd+N preserves the prompt and surviving image when a captured paste fails', async ({ page }) => {
  await heldNewTask(page);
  await startHeldDraft(page);
  const prompt = page.locator('#prompt');
  const question = 'Please describe the attached images.';
  await prompt.fill(question);
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/preview/surviving.png'] })));
  const images = page.locator('#attachments .prompt-chip-image');
  await expect(images).toContainText('surviving.png');
  await prompt.evaluate(field => {
    (window as BootWindow).__holdImageImport = true;
    const clipboardData = new DataTransfer();
    clipboardData.items.add(new File(['image bytes'], 'failed-paste.png', { type: 'image/png' }));
    field.dispatchEvent(new ClipboardEvent('paste', { bubbles: true, cancelable: true, clipboardData }));
  });
  await page.waitForFunction(() => typeof (window as BootWindow).__releaseImageImport === 'function');
  await prompt.press('Enter');
  await page.evaluate(() => (window as BootWindow).__releaseImageImport!('Could not import pasted image'));
  await expect(page.locator('#toast')).toContainText('Could not import pasted image');
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  await expect(prompt).toHaveValue(question);
  await expect(images).toHaveCount(1);
  await expect(images).toContainText('surviving.png');
  expect(await sent(page)).toEqual([]);

  await prompt.press('Enter');
  await expect.poll(() => sent(page)).toEqual([{ sessionId: await promptSession(page), text: expect.stringContaining('Attached image: surviving.png') }]);
});

test('a failed New task creation keeps text and an image for the next Cmd+N', async ({ page }) => {
  await heldNewTask(page);
  await startHeldDraft(page);
  const prompt = page.locator('#prompt');
  const text = 'Keep this\nafter the failure.\nIt is a multiline draft.\nFit it on the first frame.\nKeep the attachment too.';
  await prompt.fill(text);
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/preview/retry-image.png'] })));
  const image = page.locator('#attachments .prompt-chip-image');
  await expect(image).toContainText('retry-image.png');
  await page.evaluate(() => {
    const w = window as BootWindow;
    w.__holdDraft = false;
    w.__releaseDraft!('Could not create task');
  });
  await expect(page.locator('#toast')).toContainText('Could not create task');
  await expect(prompt).toHaveAttribute('data-session-id', 'session-1');
  await expect(image).toHaveCount(0);
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  const stored = await page.evaluate(() => JSON.parse(localStorage.getItem('pandacode.draft:new:project-1') ?? '{}').text);
  expect(stored).toBe(text);
  await page.evaluate(() => {
    const w = window as BootWindow;
    delete w.__releaseDraft;
    w.__holdDraft = true;
  });
  const pending = await page.evaluate(() => new Promise<{ id?: string; height: number }>(resolve => {
    document.querySelector<HTMLElement>('.sidebar-actions .new-task-button')!.click();
    requestAnimationFrame(() => {
      const field = document.querySelector<HTMLTextAreaElement>('#prompt')!;
      resolve({ id: field.dataset.sessionId, height: field.getBoundingClientRect().height });
    });
  }));
  expect(pending.id).toMatch(/^pending-draft:/);
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  await page.waitForFunction(() => typeof (window as BootWindow).__releaseDraft === 'function');
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  await expect(prompt).toHaveValue(text);
  await expect(image).toContainText('retry-image.png');
  const hydrated = await prompt.evaluate(field => field.getBoundingClientRect().height);
  expect(Math.abs(pending.height - hydrated), 'the multiline prompt is fitted before its first paint').toBeLessThanOrEqual(1);
});

test('a failed New task creation keeps an attached project file for the next Cmd+N', async ({ page }) => {
  await heldNewTask(page);
  await startHeldDraft(page);
  const prompt = page.locator('#prompt');
  await expect(prompt).toHaveValue('');
  await page.getByRole('button', { name: 'Attach files for context', exact: true }).click();
  await page.getByRole('menuitem', { name: 'Project files', exact: true }).click();
  await page.getByRole('button', { name: 'Attach package.json', exact: true }).click();
  const chip = page.getByRole('button', { name: 'Remove package.json', exact: true });
  await expect(chip).toBeVisible();
  await page.evaluate(() => {
    const w = window as BootWindow;
    const reject = w.__releaseDraft!;
    delete w.__releaseDraft;
    reject('Could not create task');
  });
  await expect(page.locator('#toast')).toContainText('Could not create task');
  await expect(prompt).toHaveAttribute('data-session-id', 'session-1');
  await expect(chip).toHaveCount(0);
  await startHeldDraft(page);
  await expect(chip).toBeVisible();
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  await expect(chip).toBeVisible();
});

test('Cmd+N keeps a draft with only an attached project file across thread switches', async ({ page }) => {
  await heldNewTask(page);
  await startHeldDraft(page);
  const field = page.locator('#prompt');
  await page.getByRole('button', { name: 'Attach files for context', exact: true }).click();
  await page.getByRole('menuitem', { name: 'Project files', exact: true }).click();
  await page.getByRole('button', { name: 'Attach package.json', exact: true }).click();
  const chip = page.getByRole('button', { name: 'Remove package.json', exact: true });
  await expect(chip).toBeVisible();
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(field).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  const created = (await promptSession(page))!;
  await expect(chip).toBeVisible();

  await page.locator('#navigation .task-item[data-id="session-1"]').click();
  await expect(field).toHaveAttribute('data-session-id', 'session-1');
  await expect(chip).toHaveCount(0);
  await page.evaluate(() => { (window as BootWindow).__holdDraft = false; });
  await page.keyboard.press('ControlOrMeta+n');
  await expect(field).toHaveAttribute('data-session-id', created);
  await expect(field).toHaveValue('');
  await expect(chip).toBeVisible();
});

test('a pending image import keeps the draft and its fallback out of the thread switched to', async ({ page }) => {
  await heldNewTask(page);
  await startHeldDraft(page);
  await page.evaluate(() => {
    (window as BootWindow).__holdImageImport = true;
    window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/preview/unreadable.png'] }));
  });
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseImageImport)).toBe('function');
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  const prompt = page.locator('#prompt');
  await expect(prompt).toHaveAttribute('data-session-id', 'session-2');
  await prompt.fill('This belongs to the other thread');
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');

  await page.evaluate(() => (window as BootWindow).__releaseImageImport!('Could not read image'));
  await expect(page.locator('#toast')).toContainText('Could not read image');
  await expect(prompt).toHaveValue('This belongs to the other thread');
  expect(await page.evaluate(() => (window as BootWindow).__discarded ?? [])).toEqual([]);
  await page.keyboard.press('ControlOrMeta+n');
  await expect(prompt).not.toHaveAttribute('data-session-id', 'session-2');
  expect(await page.evaluate(() => (window as BootWindow).__drafts)).toBe(1);
});

test('a draft handoff keeps an attachment alias only until its import settles', async ({ page }) => {
  await page.route('**/src/attachments.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /const aliases = [^\n]*new Map\(\);/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, '$& window.__attachmentAliases = () => [...aliases.keys()];') });
  });
  await heldNewTask(page);
  await startHeldDraft(page);
  const aliases = () => page.evaluate(() => (window as Window & { __attachmentAliases: () => string[] }).__attachmentAliases());
  const prompt = page.locator('#prompt');
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  expect(await aliases()).toEqual([]);

  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  await page.evaluate(() => { delete (window as BootWindow).__releaseDraft; });
  await startHeldDraft(page);
  const placeholder = await prompt.getAttribute('data-session-id');
  await page.evaluate(() => {
    (window as BootWindow).__holdImageImport = true;
    window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/preview/late-image.png'] }));
  });
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseImageImport)).toBe('function');
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  expect(await aliases()).toEqual([placeholder]);
  await page.evaluate(() => (window as BootWindow).__releaseImageImport!());
  await expect(page.locator('#attachments .prompt-chip-image')).toContainText('late-image.png');
  await expect.poll(aliases).toEqual([]);
});
