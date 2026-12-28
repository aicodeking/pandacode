import { expect, test as base, type Page } from '@playwright/test';
import { computerUiArmed } from './computer-use-helpers';

const test = base.extend<{ appearance: { theme: string; scale: number } | null }>({
  appearance: [null, { option: true }],
});

const prompt = (page: Page) => page.getByRole('textbox', { name: 'Message your coding agent', exact: true });
const panel = (page: Page) => page.getByRole('region', { name: 'Queued messages', exact: true });
const rows = (page: Page) => panel(page).locator('.queue-row');
const calls = (page: Page, name: string): Promise<any[]> => page.evaluate(name => ((window as any).__queueCalls ?? []).filter((c: any) => c.command === name), name);
const emit = (page: Page, event: Record<string, unknown>) => page.evaluate(event => {
  // Native storage marks the task idle when its run ends; the held preview run does not.
  if (event.kind === 'done') (window as any).__queueSession(event.sessionId).status = 'idle';
  (window as any).__queueEmit('agent-event', event);
}, event);

test.beforeEach(async ({ page, appearance }) => {
  if (appearance) await page.addInitScript(({ theme, scale }) => {
    localStorage.setItem('pandacode.theme', theme);
    localStorage.setItem('pandacode.uiScale', String(scale));
  }, appearance);
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    const body = source.replace(marker, `(window.__queueCalls ??= []).push({ command, args: structuredClone(args) });
      if (command === 'send_message' && window.__holdAgent) { session(args.sessionId).status = 'running'; return; }
      if (command === 'steer_task' && window.__rejectSteer) throw new Error('No live run to steer.');
      if (command === 'queue_take_steered' && window.__pauseTake) await new Promise(resolve => { window.__finishTake = resolve; });
      if (command === 'queue_add' && window.__slowQueue) await new Promise(resolve => setTimeout(resolve, 300));
      if (command === 'get_task' && args.sessionId === window.__holdDetails) {
        window.__holdDetails = undefined;
        const snapshot = structuredClone(session(args.sessionId));
        return await new Promise(resolve => { window.__releaseDetails = () => resolve(snapshot); });
      }
      switch (command) {`);
    await route.fulfill({ response, body: body + '\nwindow.__queueEmit = emit; window.__queueSession = session; window.__queueInvoke = invoke;\n' });
  });
  await page.addInitScript(() => { (window as any).__holdAgent = true; });
  await page.goto('/');
  await expect(prompt(page)).toBeEnabled();
});

async function startRun(page: Page): Promise<void> {
  await prompt(page).fill('Build the feature');
  await prompt(page).press('Enter');
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
  await expect(prompt(page)).toBeEnabled();
}

test('queues messages during a run, edits and reorders them, and steers mid-turn', async ({ page }) => {
  await startRun(page);
  await expect(prompt(page)).toHaveAttribute('placeholder', /Queue a follow-up · ⌘↩ steers now/);
  await prompt(page).fill('First follow-up');
  await prompt(page).press('Enter');
  await prompt(page).fill('Second follow-up');
  await prompt(page).press('Enter');
  await expect(rows(page).locator('.queue-text')).toHaveText(['First follow-up', 'Second follow-up']);
  await expect(prompt(page)).toHaveValue('');
  await expect(panel(page)).toContainText(/Waiting – .+ is working/);
  await rows(page).nth(1).dragTo(rows(page).nth(0));
  await expect(rows(page).locator('.queue-text')).toHaveText(['Second follow-up', 'First follow-up']);
  await panel(page).getByRole('button', { name: 'Edit queued message 1' }).click();
  await panel(page).getByRole('textbox', { name: 'Edit queued message' }).fill('Second follow-up, edited');
  await panel(page).getByRole('button', { name: 'Save' }).click();
  await expect(rows(page).first().locator('.queue-text')).toHaveText('Second follow-up, edited');
  // Command Enter steers into the running turn instead of queuing.
  await prompt(page).fill('Also cover the edge case');
  await prompt(page).press('ControlOrMeta+Enter');
  await expect.poll(async () => (await calls(page, 'steer_task')).map(c => c.args.text)).toEqual(['Also cover the edge case']);
  await expect(page.locator('#transcript .user-message').last()).toContainText('Also cover the edge case');
  await expect(rows(page)).toHaveCount(2);
  await panel(page).getByRole('button', { name: 'Remove queued message 2' }).click();
  await expect(rows(page)).toHaveCount(1);
});

test('delivers the next message when a run finishes and holds after a failure or a restart', async ({ page }) => {
  await startRun(page);
  for (const text of ['Next step', 'Then this']) { await prompt(page).fill(text); await prompt(page).press('Enter'); }
  await expect(rows(page)).toHaveCount(2);
  await emit(page, { sessionId: 'session-1', kind: 'done', text: '' });
  await expect.poll(async () => (await calls(page, 'send_message')).map(c => c.args.text)).toEqual(['Build the feature', 'Next step']);
  await expect(rows(page)).toHaveCount(1);
  // A failed run holds the queue until Resume.
  await emit(page, { sessionId: 'session-1', kind: 'error', text: 'Usage limit reached' });
  await emit(page, { sessionId: 'session-1', kind: 'done', text: '' });
  await expect(panel(page)).toContainText('Paused after the run failed');
  expect((await calls(page, 'send_message')).length).toBe(2);
  await page.reload();
  await expect(panel(page)).toContainText('Paused after restart');
  await expect(rows(page).locator('.queue-text')).toHaveText(['Then this']);
  await panel(page).getByRole('button', { name: 'Resume' }).click();
  await expect.poll(async () => (await calls(page, 'send_message')).map(c => c.args.text)).toEqual(['Then this']);
  await expect(panel(page)).toHaveCount(0);
});

test('a returned message a phone removes and puts back with Undo waits for Resume again', async ({ page }) => {
  await startRun(page);
  await prompt(page).fill('Came back');
  await prompt(page).press('Enter');
  await expect(rows(page)).toHaveCount(1);
  await page.reload();
  await expect(panel(page)).toContainText('Paused after restart');
  // The phone removes it: the page frees its restart hold by itself, and tells the host that nobody asked for it.
  await page.evaluate(() => {
    (window as any).__entries = localStorage.getItem('pandacode.preview.queue');
    localStorage.setItem('pandacode.preview.queue', '[]');
    (window as any).__queueEmit('queue-changed', { sessionId: 'session-1' });
  });
  await expect(panel(page)).toHaveCount(0);
  await expect.poll(async () => (await calls(page, 'set_queue_hold')).map(c => c.args).at(-1)).toEqual({ sessionId: 'session-1', held: false, settled: true });
  // Undo: the host holds the queue again and says so with the entry.
  await page.evaluate(() => {
    localStorage.setItem('pandacode.preview.queue', (window as any).__entries);
    (window as any).__queueEmit('queue-changed', { sessionId: 'session-1', held: true, reason: 'stopped', holdSeq: 1e6 });
  });
  await expect(rows(page).locator('.queue-text')).toHaveText(['Came back']);
  await page.evaluate(() => (window as any).__queueEmit('queue-changed', { sessionId: 'session-1' }));
  await expect(panel(page).getByRole('button', { name: 'Resume' })).toBeVisible();
  expect(await calls(page, 'send_message')).toHaveLength(0);
  await panel(page).getByRole('button', { name: 'Resume' }).click();
  await expect.poll(async () => (await calls(page, 'send_message')).map(c => c.args.text)).toEqual(['Came back']);
  expect((await calls(page, 'set_queue_hold')).at(-1).args).toEqual({ sessionId: 'session-1', held: false });
});

test('queues a steer the running turn rejects', async ({ page }) => {
  await startRun(page);
  await page.evaluate(() => { (window as any).__rejectSteer = true; });
  await prompt(page).fill('Steer attempt');
  await prompt(page).press('ControlOrMeta+Enter');
  await expect(page.locator('#toast')).toContainText('Queued instead');
  await expect(rows(page).locator('.queue-text')).toHaveText(['Steer attempt']);
});

for (const theme of ['light', 'dark']) for (const scale of [1, 1.6]) test.describe(`${theme}, ${scale * 100}%`, () => {
  test.use({ appearance: { theme, scale }, viewport: { width: 1700, height: 540 }, reducedMotion: 'reduce' });

  test('rejected steer stays readable and independent of the draft', async ({ page, browserName }) => {
    const tab = browserName === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab';
    test.slow();
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    expect(await prompt(page).evaluate(el => parseFloat(getComputedStyle(el).fontSize))).toBeCloseTo(16 * scale, 2);
    await startRun(page);
    await page.evaluate(() => { (window as any).__rejectSteer = true; });
    const rejected = 'Check the narrow layout.', draft = 'Keep the sidebar open.';
    await prompt(page).fill(rejected);
    await prompt(page).press('ControlOrMeta+Enter');
    const message = rows(page).locator('.queue-text');
    await expect(message).toHaveText([rejected]);
    await prompt(page).fill(draft);

    const form = page.locator('#composer');
    const badge = rows(page).getByText('Not steered', { exact: true });
    const reason = rows(page).getByText('No live run to steer.', { exact: true });
    const actions = [`Steer now: ${rejected}`, `Send now: ${rejected}`, 'Edit queued message 1', 'Remove queued message 1'];
    for (const width of [420, 419, 421, 360, 890, 298]) await test.step(`${width}px form`, async () => {
      // The desktop composer has two 30px gutters outside the form.
      await page.locator('#composer-area').evaluate((area, px) => { area.style.width = `${px + 60}px`; }, width);
      await expect(form).toHaveCSS('width', `${width}px`);
      await expect(message).toBeInViewport({ ratio: 1 });
      // Text content survives ellipsis even when sibling actions squeeze the preview to a few pixels.
      const size = await message.evaluate(el => ({
        width: el.clientWidth, height: el.clientHeight, textWidth: el.scrollWidth, textHeight: el.scrollHeight,
      }));
      if (width <= 421) expect(size.width).toBeGreaterThanOrEqual(width - 60);
      expect(size.width).toBeGreaterThanOrEqual(size.textWidth);
      expect(size.height).toBeGreaterThanOrEqual(size.textHeight);
      await expect(reason).toBeInViewport({ ratio: 1 });
      await rows(page).focus();
      await page.keyboard.press(tab);
      await expect(badge).toBeFocused();
      for (const name of actions) {
        const button = rows(page).getByRole('button', { name, exact: true });
        await page.keyboard.press(tab);
        await expect(button).toBeFocused();
        await expect(button).toBeInViewport({ ratio: 1 });
        await expect(button).toBeEnabled();
      }
      await expect(prompt(page)).toHaveValue(draft);
      await expect(prompt(page)).toBeInViewport({ ratio: 1 });
      for (const name of ['Edit draft', 'Steer the running turn', 'Clear draft', 'Stop task']) {
        const button = form.getByRole('button', { name, exact: true });
        await expect(button).toBeInViewport({ ratio: 1 });
        await expect(button).toBeEnabled();
      }
      for (const selector of ['#model-picker-trigger', '#mode-picker-trigger']) {
        await expect(form.locator(selector)).toBeDisabled();
      }
    });

    // From Remove, go back to Edit and discard a change to the queued text only.
    await page.keyboard.press(`Shift+${tab}`);
    await page.keyboard.press('Enter');
    const editor = panel(page).getByRole('textbox', { name: 'Edit queued message' });
    await expect(editor).toBeFocused();
    await expect(editor).toHaveValue(rejected);
    await editor.fill('Temporary change');
    await expect(prompt(page)).toHaveValue(draft);
    await panel(page).getByRole('button', { name: 'Cancel edit' }).press('Enter');
    await expect(message).toHaveText([rejected]);
    await expect(prompt(page)).toHaveValue(draft);
    expect((await calls(page, 'steer_task')).map(c => c.args.text)).toEqual([rejected]);
    expect(await calls(page, 'stop_session')).toEqual([]);
  });
});

test('keeps every message when typing quickly while the queue is being saved', async ({ page }) => {
  await startRun(page);
  await page.evaluate(() => { (window as any).__slowQueue = true; });
  // Type with the keyboard, as a person would, while earlier saves re-render the composer.
  for (const text of ['One', 'Two', 'Three']) { await page.keyboard.type(text); await page.keyboard.press('Enter'); }
  await expect(rows(page).locator('.queue-text')).toHaveText(['One', 'Two', 'Three']);
  await expect(prompt(page)).toBeFocused();
  await expect(prompt(page)).toHaveValue('');
});

test('a follow-up queued by an agent for an idle task is sent right away', async ({ page }) => {
  await page.evaluate(async () => {
    // The app's own preview instance: a fresh import can load a second copy (Vite adds ?t= after an edit).
    await (window as any).__queueInvoke('queue_add', { sessionId: 'session-2', text: 'Queued by the architect', attachments: [] });
    (window as any).__queueEmit('queue-changed', { sessionId: 'session-2' });
  });
  await expect.poll(async () => (await calls(page, 'send_message')).map(c => [c.args.sessionId, c.args.text])).toEqual([['session-2', 'Queued by the architect']]);
});

test('a queued message waiting on a thread load that a switch left still goes once its details land', async ({ page }) => {
  // session-2's details are held, so its first load is still waiting for them when a follow-up is queued for it.
  await page.evaluate(() => { (window as any).__holdDetails = 'session-2'; });
  await page.locator('.task-item[data-id="session-2"]').click();
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseDetails)).toBe('function');
  await page.evaluate(async () => {
    await (window as any).__queueInvoke('queue_add', { sessionId: 'session-2', text: 'Queued while loading', attachments: [] });
    (window as any).__queueEmit('queue-changed', { sessionId: 'session-2' });
  });
  await expect(rows(page).locator('.queue-text')).toHaveText(['Queued while loading']);
  // Nothing goes while the load that knows the team is pending; then the reader moves on before it lands.
  expect(await calls(page, 'send_message')).toHaveLength(0);
  await page.locator('.task-item[data-id="session-1"]').click();
  await expect(page.locator('.task-item[data-id="session-1"]')).toHaveAttribute('aria-current', 'page');
  // Away from the thread it may go before or after the details land (native routes a team thread's message to its team
  // either way), but it goes once.
  await page.evaluate(() => (window as any).__releaseDetails());
  await expect.poll(async () => (await calls(page, 'send_message')).map(c => [c.args.sessionId, c.args.text])).toEqual([['session-2', 'Queued while loading']]);
});

test('Send now delivers a held entry right away and keeps the rest held', async ({ page }) => {
  await startRun(page);
  for (const text of ['Later', 'Urgent']) { await prompt(page).fill(text); await prompt(page).press('Enter'); }
  await emit(page, { sessionId: 'session-1', kind: 'error', text: 'Boom' });
  await emit(page, { sessionId: 'session-1', kind: 'done', text: '' });
  await expect(panel(page)).toContainText('Paused after the run failed');
  await panel(page).getByRole('button', { name: 'Send now: Urgent' }).click();
  await expect.poll(async () => (await calls(page, 'send_message')).map(c => c.args.text)).toEqual(['Build the feature', 'Urgent']);
  await expect(rows(page).locator('.queue-text')).toHaveText(['Later']);
  await emit(page, { sessionId: 'session-1', kind: 'done', text: '' });
  await expect(panel(page)).toContainText('Paused after the run failed');
  expect((await calls(page, 'send_message')).length).toBe(2);
});

test('Send now falls back to stopping the run when it cannot steer, and keeps the others in order', async ({ page }) => {
  await startRun(page);
  await page.evaluate(() => { (window as any).__rejectSteer = true; });
  for (const text of ['One', 'Two', 'Three']) { await prompt(page).fill(text); await prompt(page).press('Enter'); }
  await panel(page).getByRole('button', { name: 'Send now: Three' }).click();
  await expect.poll(async () => (await calls(page, 'stop_session')).length).toBe(1);
  await expect.poll(async () => (await calls(page, 'send_message')).map(c => c.args.text)).toEqual(['Build the feature', 'Three']);
  await expect(rows(page).locator('.queue-text')).toHaveText(['One', 'Two']);
  // The stop was for Send now, so the rest are not paused: they follow when this run ends.
  await expect(panel(page)).toContainText(/Waiting – .+ is working/);
  await emit(page, { sessionId: 'session-1', kind: 'done', text: '' });
  await expect.poll(async () => (await calls(page, 'send_message')).map(c => c.args.text)).toEqual(['Build the feature', 'Three', 'One']);
  await expect(rows(page).locator('.queue-text')).toHaveText(['Two']);
});

test('a side queue edit survives redraws independently of the main queue edit', async ({ page }) => {
  await startRun(page);
  await prompt(page).fill('/btw side question');
  await prompt(page).press('Enter');
  await expect(page.getByRole('button', { name: 'Stop side thread', exact: true })).toBeVisible();
  const sideId = (await calls(page, 'send_message')).at(-1).args.sessionId;
  const add = (text: string, sessionId = sideId) => page.evaluate(args => (window as any).__queueInvoke('queue_add', args), { sessionId, text, attachments: [] });
  const side = page.locator('.btw-above'), main = page.locator('#composer');
  const editor = side.locator('.queue-edit'), other = main.locator('.queue-edit');
  await add('Main', 'session-1');
  await add('Side');
  await main.locator('[data-action="queue-edit"]').click();
  await other.fill('Main draft');
  await side.locator('[data-action="queue-edit"]').click();
  await expect(editor).toBeFocused();
  await editor.fill('Side draft');
  await editor.evaluate((e: HTMLTextAreaElement) => e.setSelectionRange(2, 6, 'backward'));
  await add('Second');
  await expect(side.locator('.queue-row')).toHaveCount(2);
  expect(await editor.inputValue()).toBe('Side draft');
  await expect(editor).toBeFocused();
  expect(await editor.evaluate((e: HTMLTextAreaElement) => [e.selectionStart, e.selectionEnd, e.selectionDirection])).toEqual([2, 6, 'backward']);
  await editor.fill('');
  await other.focus();
  await add('Third');
  await expect(side.locator('.queue-row')).toHaveCount(3);
  await expect(editor).toHaveValue('');
  await expect(other).toBeFocused();
  await add('Another main', 'session-1');
  await expect(main.locator('.queue-row')).toHaveCount(2);
  await expect(other).toHaveValue('Main draft');
  await side.locator('[data-action="queue-cancel"]').click();
  await expect(editor).toHaveCount(0);
  await side.locator('[data-action="queue-edit"]').first().click();
  await expect(editor).toHaveValue('Side');
  await editor.fill('  Saved  ');
  await editor.press('ControlOrMeta+Enter');
  await expect(side.locator('.queue-text')).toHaveText(['Saved', 'Second', 'Third']);
  await side.locator('[data-action="queue-edit"]').first().click();
  await expect(editor).toHaveValue('Saved');
  await side.locator('[data-action="queue-edit"]').first().click();
  await expect(editor).toHaveValue('Second');
  await main.locator('[data-action="queue-save"]').click();
  await expect(main.locator('.queue-text')).toHaveText(['Main draft', 'Another main']);
});

test('an edit saved between steer and removal stays queued without a change event', async ({ page }) => {
  await startRun(page);
  await prompt(page).fill('Original');
  await prompt(page).press('Enter');
  await page.evaluate(() => { (window as any).__pauseTake = true; });
  await rows(page).locator('[data-action="queue-steer"]').click();
  await page.waitForFunction(() => !!(window as any).__finishTake);
  await page.evaluate(() => {
    const key = 'pandacode.preview.queue', entries = JSON.parse(localStorage.getItem(key)!);
    entries[0].text = 'Edited elsewhere';
    localStorage.setItem(key, JSON.stringify(entries));
    (window as any).__finishTake();
  });
  await expect(rows(page).locator('.queue-text')).toHaveText(['Edited elsewhere']);
  expect((await calls(page, 'steer_task')).map(c => c.args.text)).toEqual(['Original']);
});

test('Steer sends a queued entry into a steerable running turn', async ({ page }) => {
  await startRun(page);
  for (const text of ['Keep', 'Steer me']) { await prompt(page).fill(text); await prompt(page).press('Enter'); }
  const steer = panel(page).getByRole('button', { name: 'Steer now: Steer me' });
  await expect(steer).toHaveText('Steer');
  await steer.click();
  await expect.poll(async () => (await calls(page, 'steer_task')).map(c => c.args.text)).toEqual(['Steer me']);
  await expect(rows(page).locator('.queue-text')).toHaveText(['Keep']);
  expect(await calls(page, 'stop_session')).toEqual([]);
});

test('queue ignores the Enter that commits an IME composition', async ({ page }) => {
  await startRun(page);
  await prompt(page).fill('変換');
  await prompt(page).dispatchEvent('keydown', { key: 'Enter', keyCode: 229 });
  await expect(prompt(page)).toHaveValue('変換');
  await expect(rows(page)).toHaveCount(0);
  await prompt(page).press('Enter');
  await expect(rows(page).locator('.queue-text')).toHaveText(['変換']);
});

test('an Escape that cancels an IME conversion does not stop the run, and a normal one does', async ({ page }) => {
  await startRun(page);
  await prompt(page).fill('変換');
  await prompt(page).dispatchEvent('keydown', { key: 'Escape', keyCode: 229 });
  // A stop would be recorded by the time this later command is.
  await page.evaluate(() => (window as any).__queueInvoke('list_projects'));
  expect(await calls(page, 'stop_session')).toEqual([]);
  await expect(prompt(page)).toHaveValue('変換');
  await prompt(page).press('Escape');
  await expect.poll(async () => (await calls(page, 'stop_session')).length).toBe(1);
});

for (const [name, ime] of [['keyCode 229', { keyCode: 229 }], ['isComposing', { isComposing: true }]] as const) {
  const enter = { key: 'Enter', ...ime };

  test(`the composer and its pickers ignore an Enter with ${name}`, async ({ page }) => {
    await prompt(page).fill('変換');
    await prompt(page).dispatchEvent('keydown', enter);
    await expect(prompt(page)).toHaveValue('変換');
    expect(await calls(page, 'send_message')).toEqual([]);
    const picker = page.getByRole('listbox').first();
    // An open picker makes the prompt a combobox, so reach it by id.
    const draft = page.locator('#prompt');
    for (const text of ['/c', 'Read @s']) {
      await draft.fill(text);
      await expect(picker).toBeVisible();
      await draft.dispatchEvent('keydown', enter);
      await expect(draft).toHaveValue(text);
      await expect(picker).toBeVisible();
    }
    expect(await calls(page, 'send_message')).toEqual([]);
  });

  test(`the command palette ignores an Enter with ${name}`, async ({ page }) => {
    await page.keyboard.press('ControlOrMeta+k');
    const search = page.getByRole('textbox', { name: 'Search tasks and commands' });
    await search.fill('Settings');
    await search.dispatchEvent('keydown', enter);
    await expect(search).toBeVisible();
    await search.press('Enter');
    await expect(search).toBeHidden();
  });

  test(`the model picker ignores an Enter with ${name}`, async ({ page }) => {
    await page.getByRole('button', { name: /^Model: / }).click();
    const search = page.getByRole('combobox').first();
    await expect(search).toBeFocused();
    await search.dispatchEvent('keydown', enter);
    await expect(search).toBeVisible();
    await search.press('Enter');
    await expect(search).toBeHidden();
  });

  test(`find in thread ignores an Enter with ${name}`, async ({ page }) => {
    await prompt(page).fill('needle needle');
    await prompt(page).press('Enter');
    await page.keyboard.press('ControlOrMeta+f');
    const find = page.getByRole('search');
    await find.getByRole('searchbox', { name: 'Find in thread', exact: true }).fill('needle');
    const input = find.getByRole('searchbox', { name: 'Find in thread', exact: true });
    await expect(find.locator('.thread-find-count')).toHaveText('1 of 2');
    await input.dispatchEvent('keydown', enter);
    await expect(find.locator('.thread-find-count')).toHaveText('1 of 2');
    await input.press('Enter');
    await expect(find.locator('.thread-find-count')).toHaveText('2 of 2');
  });
}

test('an unattended queued entry is marked Not started here only while computer use is on', async ({ page }) => {
  await startRun(page);
  await prompt(page).fill('From a schedule');
  await prompt(page).press('Enter');
  await expect(rows(page).locator('.queue-text')).toHaveText(['From a schedule']);
  // Pre-upgrade rows read as unattended: with computer use off (the preview default) that means nothing to the user.
  const markUnattended = () => page.evaluate(() => {
    const entries = JSON.parse(localStorage.getItem('pandacode.preview.queue') ?? '[]');
    localStorage.setItem('pandacode.preview.queue', JSON.stringify(entries.map((e: any) => ({ ...e, unattended: true }))));
    (window as any).__queueEmit('queue-changed', { sessionId: entries[0].sessionId });
  });
  await markUnattended();
  await expect(rows(page).first()).toHaveAccessibleName('Queued message 1: From a schedule');
  await expect(rows(page).first().getByText('Not started here')).toHaveCount(0);
  await computerUiArmed(page);
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true }));
  // The composer hint follows the same state.
  await expect(prompt(page)).toHaveAttribute('aria-description', /running app/);
  await markUnattended();
  await expect(rows(page).first().getByText('Not started here', { exact: true })).toBeVisible();
  await expect(rows(page).first()).toHaveAccessibleName('Queued message 1, not started here: From a schedule');
});

test('an unattended queued entry is marked Not started here with computer use on but Accessibility missing', async ({ page }) => {
  await startRun(page);
  await prompt(page).fill('From a schedule');
  await prompt(page).press('Enter');
  await expect(rows(page).locator('.queue-text')).toHaveText(['From a schedule']);
  await computerUiArmed(page);
  // Computer tools need only the switch: a steer into such a run is refused, so the badge says so without Accessibility.
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true, accessibility: false }));
  await expect(async () => {
    await page.evaluate(() => {
      const entries = JSON.parse(localStorage.getItem('pandacode.preview.queue') ?? '[]');
      localStorage.setItem('pandacode.preview.queue', JSON.stringify(entries.map((e: any) => ({ ...e, unattended: true }))));
      (window as any).__queueEmit('queue-changed', { sessionId: entries[0].sessionId });
    });
    await expect(rows(page).first().getByText('Not started here', { exact: true })).toBeVisible({ timeout: 1000 });
  }).toPass();
  await expect(prompt(page)).not.toHaveAttribute('aria-description', /running app/);
});

test('after a refusal, an unattended entry offers no Send now and says how to send it as yours', async ({ page }) => {
  await startRun(page);
  await computerUiArmed(page);
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true }));
  await expect(prompt(page)).toHaveAttribute('aria-description', /running app/);
  await prompt(page).fill('From a schedule');
  await prompt(page).press('Enter');
  await expect(rows(page).locator('.queue-text')).toHaveText(['From a schedule']);
  await page.evaluate(() => {
    const entries = JSON.parse(localStorage.getItem('pandacode.preview.queue') ?? '[]');
    localStorage.setItem('pandacode.preview.queue', JSON.stringify(entries.map((e: any) => ({ ...e, unattended: true }))));
    (window as any).__previewComputerRuns = [entries[0].sessionId];
    (window as any).__queueEmit('queue-changed', { sessionId: entries[0].sessionId });
  });
  const row = rows(page).first();
  await expect(row.getByText('Not started here', { exact: true })).toBeVisible();
  await row.getByRole('button', { name: 'Send now: From a schedule' }).click();
  await expect(page.locator('#toast')).toContainText('To send it now as yours, copy it into the composer.');
  await expect(row.getByRole('button', { name: 'Send now: From a schedule' })).toHaveCount(0);
  await expect(row.getByRole('button', { name: 'Steer now: From a schedule' })).toHaveCount(0);
  await expect(row.locator('.queue-badge')).toHaveAccessibleDescription(/To send it now as yours, copy it into the composer\.$/);
  await expect(rows(page).locator('.queue-text')).toHaveText(['From a schedule']);
});

test('leaving a New task keeps its queued first message', async ({ page }) => {
  await page.locator('.new-task-button').click();
  await expect(prompt(page)).not.toHaveAttribute('data-session-id', /^(session-1$|pending-draft:)/);
  await expect(prompt(page)).toBeEnabled();
  const sessionId = await prompt(page).getAttribute('data-session-id');
  await page.evaluate(async sessionId => {
    const invoke = (window as any).__queueInvoke;
    await invoke('set_queue_hold', { sessionId, held: true, reason: 'failed' });
    await invoke('queue_add', { sessionId, text: 'First message', attachments: [] });
  }, sessionId);
  await expect(rows(page).locator('.queue-text')).toHaveText(['First message']);
  await page.locator('.task-item[data-id="session-2"]').click();
  await expect(prompt(page)).toHaveAttribute('data-session-id', 'session-2');
  expect((await calls(page, 'discard_draft')).map(call => call.args.sessionId)).not.toContain(sessionId);
});

test('a queue edit survives leaving the thread, including an empty edit', async ({ page }) => {
  await startRun(page);
  await prompt(page).fill('Original');
  await prompt(page).press('Enter');
  await panel(page).getByRole('button', { name: 'Edit queued message 1' }).click();
  const editor = panel(page).locator('.queue-edit');
  for (const text of ['\nUnsaved <draft>', '', 'Final edit']) {
    await editor.fill(text);
    await page.locator('.task-item[data-id="session-2"]').click();
    await expect(editor).toHaveCount(0);
    await page.locator('.task-item[data-id="session-1"]').click();
    await expect(editor).toHaveValue(text);
  }
  await editor.press('ControlOrMeta+Enter');
  await expect(rows(page).locator('.queue-text')).toHaveText('Final edit');
});
