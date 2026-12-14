import { expect, test, type Page } from '@playwright/test';
import type { TeamSnapshot } from '../../src/architect-types';
import { prompt, live, checkRuntimeErrors, installConcurrency, selectTask, startTask, settlePaint } from '../helpers/concurrency';

checkRuntimeErrors();


for (const beforeHydration of [true, false]) {
  test(`concurrency Enter ${beforeHydration ? 'before' : 'after'} draft hydration waits for the in-flight image`, async ({ page }) => {
    await installConcurrency(page, 1, 1);
    await page.evaluate(() => { Object.assign((window as any).__concurrent, { holdDraftCreation: true, holdImageImport: true }); });
    await page.keyboard.press('ControlOrMeta+n');
    await expect(prompt(page)).toHaveAttribute('data-session-id', /^pending-draft:/);
    await page.waitForFunction(() => typeof (window as any).__concurrent.releaseDraftCreation === 'function');
    await prompt(page).fill('Include the image.');
    await page.evaluate(() => window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/preview/hydrating.png'] })));
    await page.waitForFunction(() => typeof (window as any).__concurrent.releaseImageImport === 'function');
    if (beforeHydration) await prompt(page).press('Enter');

    await page.evaluate(() => (window as any).__concurrent.releaseDraftCreation());
    await expect(prompt(page)).not.toHaveAttribute('data-session-id', /^pending-draft:/);
    await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
    const sessionId = await prompt(page).getAttribute('data-session-id');
    if (!beforeHydration) await prompt(page).press('Enter');
    const sends = () => page.evaluate(() => (window as any).__concurrent.calls
      .filter((call: any) => call.command === 'send_message')
      .map(({ sessionId, imageIds }: any) => ({ sessionId, imageIds })));
    await settlePaint(page);
    expect(await sends()).toEqual([]);
    await page.evaluate(() => (window as any).__concurrent.releaseImageImport());
    await expect.poll(sends).toEqual([{ sessionId, imageIds: ['0f8fad5b-d9cb-469f-a165-70867728950e'] }]);
  });
}

test('concurrency returning to draft A after draft B hydrates still waits for A’s attachment', async ({ page }) => {
  await installConcurrency(page, 1, 1);
  await page.evaluate(() => { Object.assign((window as any).__concurrent, { holdDraftCreation: true, holdImageImport: true }); });
  const newTask = page.locator('.sidebar-actions .new-task-button');
  await page.keyboard.press('ControlOrMeta+n');
  await expect(prompt(page)).toHaveAttribute('data-session-id', /^pending-draft:/);
  await page.waitForFunction(() => typeof (window as any).__concurrent.releaseDraftCreation === 'function');
  await prompt(page).fill('Include draft A’s image.');
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/preview/hydrating.png'] })));
  await page.waitForFunction(() => typeof (window as any).__concurrent.releaseImageImport === 'function');
  await page.evaluate(() => {
    const fixture = (window as any).__concurrent;
    fixture.holdDraftCreation = false;
    fixture.releaseDraftCreation();
  });
  await expect(newTask).not.toHaveAttribute('aria-busy', 'true');
  const draftA = await prompt(page).getAttribute('data-session-id');
  expect(draftA).not.toMatch(/^pending-draft:|^session-1$/);

  await page.keyboard.press('ControlOrMeta+n');
  await expect(prompt(page)).not.toHaveAttribute('data-session-id', draftA!);
  await expect(newTask).not.toHaveAttribute('aria-busy', 'true');
  await expect(prompt(page)).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  await page.keyboard.press('ControlOrMeta+n');
  await expect(prompt(page)).toHaveAttribute('data-session-id', draftA!);
  await expect(prompt(page)).toHaveValue('Include draft A’s image.');
  await prompt(page).press('Enter');
  const sends = () => page.evaluate(() => (window as any).__concurrent.calls
    .filter((call: any) => call.command === 'send_message')
    .map(({ sessionId, imageIds }: any) => ({ sessionId, imageIds })));
  await settlePaint(page);
  expect(await sends()).toEqual([]);
  await page.evaluate(() => (window as any).__concurrent.releaseImageImport());
  await expect.poll(sends).toEqual([{ sessionId: draftA, imageIds: ['0f8fad5b-d9cb-469f-a165-70867728950e'] }]);
});

test('concurrency a later drop cannot take the last attachment slot from the paste captured by Enter', async ({ page }) => {
  await installConcurrency(page, 1, 1);
  await page.keyboard.press('ControlOrMeta+n');
  await expect(prompt(page)).not.toHaveAttribute('data-session-id', /^(pending-draft:|session-1$)/);
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  await expect(prompt(page)).toBeEnabled();
  await prompt(page).fill('Send these four images.');
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: [
    '/preview/one.png', '/preview/two.png', '/preview/three.png',
  ] })));
  const chips = page.locator('#attachments .prompt-chip-image');
  await expect(chips).toHaveCount(3);
  const ids = await chips.evaluateAll(items => items.map(item => item.getAttribute('data-attachment-id')));
  await prompt(page).evaluate(el => {
    (window as any).__concurrent.holdImageImport = 'fourth.png';
    const bytes = Uint8Array.from(atob('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg=='), char => char.charCodeAt(0));
    const data = new DataTransfer();
    data.items.add(new File([bytes], 'fourth.png', { type: 'image/png' }));
    el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
  });
  await page.waitForFunction(() => typeof (window as any).__concurrent.releaseImageImport === 'function');
  await prompt(page).press('Enter');
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/preview/fifth.png'] })));
  await page.waitForFunction(() => (window as any).__concurrent.calls
    .some((call: any) => call.command === 'import_prompt_image' && call.path === '/preview/fifth.png'));
  await settlePaint(page);
  await expect(page.locator('#toast')).not.toContainText('fifth.png');
  await expect(chips).toHaveCount(3);
  const sends = () => page.evaluate(() => (window as any).__concurrent.calls
    .filter((call: any) => call.command === 'send_message')
    .map(({ text, imageIds }: any) => ({ text, imageIds })));
  expect(await sends()).toEqual([]);
  await page.evaluate(() => (window as any).__concurrent.releaseImageImport());
  await expect.poll(sends).toEqual([{
    text: expect.stringMatching(/^Send these four images\.[\s\S]*Attached image: fourth\.png/),
    imageIds: [...ids, '0f8fad5b-d9cb-469f-a165-70867728950e'],
  }]);
  expect((await sends())[0].text).not.toContain('fifth.png');
  await expect(page.locator('#prompt')).toHaveValue('/preview/fifth.png');
});

test('concurrency a later image takes the last attachment slot after an earlier import fails', async ({ page }) => {
  await installConcurrency(page, 1);
  await expect(prompt(page)).toBeEnabled();
  const drop = (paths: string[]) => page.evaluate(detail => window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail })), paths);
  await drop(['/preview/one.png', '/preview/two.png', '/preview/three.png']);
  const chips = page.locator('#attachments .prompt-chip-image');
  await expect(chips).toHaveCount(3);
  await page.evaluate(() => { (window as any).__concurrent.holdImageImport = 'broken.png'; });
  await prompt(page).evaluate(el => {
    const data = new DataTransfer();
    data.items.add(new File(['broken'], 'broken.png', { type: 'image/png' }));
    el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
  });
  await page.waitForFunction(() => typeof (window as any).__concurrent.releaseImageImport === 'function');
  await drop(['/preview/valid.png']);
  await page.waitForFunction(() => (window as any).__concurrent.calls
    .some((call: any) => call.command === 'import_prompt_image' && call.path === '/preview/valid.png'));
  await settlePaint(page);
  await expect(chips).toHaveCount(3);
  await page.evaluate(() => (window as any).__concurrent.releaseImageImport('Controlled image import failed'));
  await expect(chips).toHaveCount(4);
  await expect(chips.last()).toContainText('valid.png');
  await expect(prompt(page)).toHaveValue('');
});

test('concurrency switching threads during a side slash command restores the original side draft', async ({ page }) => {
  await installConcurrency(page, 2);
  await expect(prompt(page)).toBeEnabled();
  await prompt(page).fill('/btw Open a side conversation');
  await prompt(page).press('Enter');
  const sideInput = page.locator('.btw-input');
  const sideSend = page.getByRole('button', { name: 'Send to side thread', exact: true });
  await expect(sideInput).toBeVisible();
  const sideSession = () => page.evaluate(() => (window as any).__concurrent.calls
    .find((call: any) => call.command === 'send_message' && call.text.startsWith('Open a side conversation'))?.sessionId as string);
  await expect.poll(sideSession).toBeTruthy();
  const sideId = await sideSession();
  const visibility = () => page.evaluate(() => {
    const { visible, visibleSecondary, visibleViewerId } = (window as any).__previewHints;
    return { visible, visibleSecondary, visibleViewerId };
  });
  await expect.poll(visibility).toEqual({ visible: 'session-1', visibleSecondary: sideId, visibleViewerId: null });
  const command = '/side-question Follow up here';
  await page.evaluate(({ sideId, command }) => {
    const fixture = (window as any).__concurrent;
    fixture.tasks[sideId].done();
    fixture.holdSideCommand = command;
  }, { sideId, command });
  await expect(sideSend).toBeEnabled();
  await sideInput.fill(command);
  await sideSend.click();
  await page.waitForFunction(() => typeof (window as any).__concurrent.releaseSideCommand === 'function');
  await selectTask(page, 2, 'conversation');
  await expect.poll(visibility).toEqual({ visible: 'session-2', visibleSecondary: null, visibleViewerId: null });
  await page.evaluate(() => (window as any).__concurrent.releaseSideCommand());
  await settlePaint(page);
  expect(await page.evaluate(() => (window as any).__concurrent.calls
    .filter((call: any) => call.command === 'send_message').map((call: any) => call.sessionId))).toEqual([sideId]);
  await selectTask(page, 1, 'conversation');
  if (!await sideInput.isVisible()) {
    await expect(prompt(page)).toBeEnabled();
    await prompt(page).fill('/btw');
    await prompt(page).press('Enter');
  }
  await expect(sideInput).toHaveValue(command);
  await expect.poll(visibility).toEqual({ visible: 'session-1', visibleSecondary: sideId, visibleViewerId: null });
  await page.locator('.btw-panel [data-btw="close"]').click();
  await expect.poll(visibility).toEqual({ visible: 'session-1', visibleSecondary: null, visibleViewerId: null });
});

for (const { submit, fails } of [{ submit: 'Enter', fails: false }, { submit: 'ControlOrMeta+Enter', fails: false }, { submit: 'Enter', fails: true }]) {
  test(`concurrency ${submit} during a run ${fails ? 'keeps the draft when its captured image fails' : 'queues the captured image and keeps a later image in the draft'}`, async ({ page }) => {
    await installConcurrency(page, 1);
    await startTask(page, 1, 'conversation');
    const field = page.locator('#prompt');
    await field.fill('Follow up with the captured image.');
    await field.evaluate(el => {
      (window as any).__concurrent.holdImageImport = 'captured.png';
      const bytes = Uint8Array.from(atob('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg=='), char => char.charCodeAt(0));
      const data = new DataTransfer();
      data.items.add(new File([bytes], 'captured.png', { type: 'image/png' }));
      el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
    });
    await page.waitForFunction(() => typeof (window as any).__concurrent.releaseImageImport === 'function');
    await field.press(submit);
    await page.evaluate(() => window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/preview/later.png'] })));
    const chips = page.locator('#attachments .prompt-chip-image');
    await expect(chips).toContainText('later.png');
    const submissions = () => page.evaluate(() => (window as any).__concurrent.calls.filter((call: any) =>
      call.command === 'queue_add' || call.command === 'steer_task'));
    expect(await submissions()).toEqual([]);
    if (fails) {
      await page.evaluate(() => (window as any).__concurrent.releaseImageImport('Controlled image import failed'));
      await expect(page.locator('#toast')).toContainText('Controlled image import failed');
      await expect(field).toHaveValue('Follow up with the captured image.');
      expect(await submissions()).toEqual([]);
    } else {
      await page.evaluate(() => (window as any).__concurrent.releaseImageImport());
      await expect.poll(submissions).toEqual([expect.objectContaining({
        command: 'queue_add', sessionId: 'session-1', text: 'Follow up with the captured image.',
        attachments: [expect.objectContaining({ kind: 'image', name: 'captured.png' })],
      })]);
      await expect(field).toHaveValue('');
    }
    await expect(chips).toHaveCount(1);
    await expect(chips).toContainText('later.png');
  });
}

test('concurrency a dropped folder releases its tentative document slot and the document cap still applies', async ({ page }) => {
  await installConcurrency(page, 1);
  await expect(prompt(page)).toBeEnabled();
  const drop = (paths: string[]) => page.evaluate(detail => window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail })), paths);
  await drop(['/preview/one.txt', '/preview/two.txt', '/preview/three.txt', '/preview/four.txt']);
  const documents = page.locator('#attachments .prompt-chip-document');
  await expect(documents).toHaveCount(4);
  await page.evaluate(() => { (window as any).__concurrent.holdFolder = '/preview/pending-folder'; });
  await drop(['/preview/pending-folder']);
  await page.waitForFunction(() => typeof (window as any).__concurrent.releaseFolder === 'function');
  await drop(['/preview/five.txt']);
  await page.waitForFunction(() => (window as any).__concurrent.calls
    .some((call: any) => call.command === 'read_document' && call.path === '/preview/five.txt'));
  await settlePaint(page);
  await expect(documents).toHaveCount(4);
  await expect(page.locator('#prompt')).toHaveValue('');
  await page.evaluate(() => (window as any).__concurrent.releaseFolder());
  await expect(page.locator('#attachments .prompt-chip-folder')).toContainText('pending-folder');
  await expect(documents).toHaveCount(5);
  await expect(documents.last()).toContainText('five.txt');
  await drop(['/preview/six.txt']);
  await expect(page.locator('#prompt')).toHaveValue('/preview/six.txt');
  await expect(documents).toHaveCount(5);
});

test('concurrency closing By the way immediately unobserves collapsed thinking output', async ({ page }) => {
  await page.addInitScript(() => {
    const observed = new Set<Element>();
    const observe = ResizeObserver.prototype.observe, unobserve = ResizeObserver.prototype.unobserve;
    ResizeObserver.prototype.observe = function (target, options) {
      if (target.matches('.btw-stream-region .thinking-text')) observed.add(target);
      observe.call(this, target, options);
    };
    ResizeObserver.prototype.unobserve = function (target) {
      observed.delete(target);
      unobserve.call(this, target);
    };
    Object.assign(window, { __observedSideThinking: observed });
  });
  await installConcurrency(page, 1, 1);
  await prompt(page).fill('/btw Check the side thread');
  await prompt(page).press('Enter');
  const region = page.locator('.btw-stream-region');
  await expect(region).toHaveAttribute('data-session-id', /.+/);
  const sessionId = await region.getAttribute('data-session-id');
  await page.evaluate(sessionId => (window as any).__previewEmit('agent-event', { sessionId, kind: 'thinking', text: 'Thinking on the side.' }), sessionId);
  const fold = region.locator('.thinking-block');
  await expect(fold).toBeVisible();
  await expect(fold).not.toHaveAttribute('open');
  const close = page.getByRole('button', { name: 'Close side thread panel', exact: true });
  const result = await close.evaluate(button => {
    const observed = (window as Window & { __observedSideThinking?: Set<Element> }).__observedSideThinking!;
    const thought = document.querySelector('.btw-stream-region .thinking-text')!;
    const before = observed.has(thought);
    (button as HTMLButtonElement).click();
    return { before, after: observed.has(thought) };
  });
  expect(result).toEqual({ before: true, after: false });
  await expect(close).toBeHidden();
});

test('concurrency makes thinking output a keyboard-scrollable region only when it overflows', async ({ page }) => {
  await installConcurrency(page, 1);
  await startTask(page, 1, 'conversation');
  const think = (text: string) => page.evaluate(text => (window as any).__previewEmit('agent-event', { sessionId: 'session-1', kind: 'thinking', text }), text);
  await think('Thinking briefly.');
  const fold = page.locator('#stream-region .thinking-block');
  await fold.locator('summary').click();
  const output = fold.locator('.thinking-text');
  await expect(output).toBeVisible();
  await expect(output).not.toHaveAttribute('tabindex');
  await expect(output).not.toHaveAttribute('role');
  await expect(output).not.toHaveAttribute('aria-label');
  await think('\nLooking at one more option.'.repeat(80));
  await expect(output).toHaveAttribute('tabindex', '0');
  await expect(fold.getByRole('region', { name: 'Thinking output', exact: true })).toBeVisible();
  await output.focus();
  await expect(output).toBeFocused();
  await page.keyboard.press('ArrowDown');
  await expect.poll(() => output.evaluate(el => el.scrollTop)).toBeGreaterThan(0);
});

test('concurrency live Markdown replaces its prefix when the streaming text tail is trimmed', async ({ page }) => {
  await installConcurrency(page, 1);
  await startTask(page, 1, 'conversation');
  const push = (text: string) => page.evaluate(text => (window as any).__concurrent.tasks['session-1'].push(text), text);
  const paragraphs = live(page).locator('p');
  await push('Old prefix.\n\nLive');
  await expect(paragraphs).toHaveText(['Old prefix.', 'Live']);
  await push(' text.');
  await expect(paragraphs).toHaveText(['Old prefix.', 'Live text.']);
  await push(' '.repeat(262_144) + '\n\nTail after trimming.');
  await expect(paragraphs).toHaveText(['Tail after trimming.']);
});
