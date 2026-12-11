import { expect, test, type Page } from '@playwright/test';
import { calls as voiceCalls, pill as voicePill, release as releaseVoice } from '../voice-test-helpers';
import { previewBody, type OpenThreadWindow, type BootWindow, sent, hints, enableClaudeWarmup, type CallWindow, recordCalls, heldNewTask, promptSession, startHeldDraft } from './helpers';

test('New task draws its empty, focused draft before create_session answers, and keeps what is typed meanwhile', async ({ page }) => {
  test.setTimeout(30_000);
  await heldNewTask(page);
  const prompt = page.locator('#prompt');
  await page.locator('#sidebar-filter').fill('wave four filter');
  // The press and the first frame after it, measured in the page: the draft is drawn and has the keyboard.
  const firstFrame = await page.evaluate(() => new Promise<{ welcome: boolean; focused: boolean; empty: boolean; session: string; sidebarFilter: string }>(resolve => {
    document.querySelector<HTMLElement>('.sidebar-actions .new-task-button')!.click();
    const sidebarFilter = document.querySelector<HTMLInputElement>('#sidebar-filter')!.value;
    requestAnimationFrame(() => {
      const field = document.querySelector<HTMLTextAreaElement>('#prompt');
      resolve({ welcome: Boolean(document.querySelector('.new-task-welcome')), focused: document.activeElement === field, empty: !document.querySelector('#transcript .message'), session: field?.dataset.sessionId ?? '', sidebarFilter });
    });
  }));
  expect(firstFrame).toEqual({ welcome: true, focused: true, empty: true, session: expect.stringMatching(/^pending-draft:/), sidebarFilter: 'wave four filter' });
  await expect(page.locator('#sidebar-filter')).toHaveValue('');
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseDraft), { message: 'create_session is out' }).toBe('function');
  await page.keyboard.type('fix the login');
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  const created = await promptSession(page);
  expect(created).toBeTruthy();
  await expect(prompt).toHaveValue('fix the login');
  await expect(prompt).toBeFocused();
  await page.keyboard.type(' flow');
  await expect(prompt).toHaveValue('fix the login flow');
  expect(await page.evaluate(() => (window as BootWindow).__drafts)).toBe(1);
  // The placeholder never reached native code.
  expect(await page.evaluate(() => (window as BootWindow).__discarded ?? [])).toEqual([]);
});

test('Enter pressed on New task\'s draft before create_session answers prewarms and sends from the created draft', async ({ page }) => {
  test.setTimeout(30_000);
  await enableClaudeWarmup(page);
  await recordCalls(page);
  await heldNewTask(page);
  const original = await promptSession(page);
  await expect.poll(async () => (await hints(page)).prewarm, { message: 'the open thread warms first' }).toEqual([original]);
  await page.locator('.sidebar-actions .new-task-button').click();
  await expect(page.locator('#prompt')).toBeFocused();
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseDraft), { message: 'create_session is out' }).toBe('function');
  await page.keyboard.type('ship it');
  await page.keyboard.press('Enter');
  expect(await sent(page), 'nothing sent from the placeholder').toEqual([]);
  expect((await hints(page)).prewarm, 'the placeholder never prewarms').toEqual([original]);
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect.poll(() => sent(page), { timeout: 10_000 }).toHaveLength(1);
  const [message] = await sent(page);
  expect(message.text).toBe('ship it');
  expect(message.sessionId).not.toMatch(/^pending-draft:/);
  expect((await hints(page)).prewarm.slice(0, 2)).toEqual([original, message.sessionId]);
  const calls = await page.evaluate(() => (window as CallWindow).__appCalls ?? []);
  const sendIndex = calls.indexOf('send_message');
  expect(sendIndex).toBeGreaterThanOrEqual(0);
  expect(calls.slice(0, sendIndex).filter(command => command === 'prewarm_claude')).toHaveLength(2);
});

test('Cmd+N keeps the focused prompt connected and commits its IME composition through hydration', async ({ page, browserName }) => {
  test.skip(browserName !== 'chromium', 'Native IME input uses Chromium CDP');
  await heldNewTask(page);
  await startHeldDraft(page);
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeFocused();
  const events = await prompt.evaluateHandle(field => {
    const events: string[] = [], ancestors = new Set<Node>();
    for (let node: Node | null = field; node; node = node.parentNode) ancestors.add(node);
    field.addEventListener('blur', () => events.push('blur'));
    field.addEventListener('compositionend', () => events.push('compositionend'));
    new MutationObserver(records => {
      for (const record of records) {
        if (Array.from(record.removedNodes).some(node => ancestors.has(node))) events.push('detached');
      }
    }).observe(document, { childList: true, subtree: true });
    return events;
  });
  const cdp = await page.context().newCDPSession(page);
  await cdp.send('Input.imeSetComposition', { text: 'にほ', selectionStart: 2, selectionEnd: 2 });
  await expect(prompt).toHaveValue('にほ');
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  await expect(page.getByRole('button', { name: 'Send message', exact: true })).toBeEnabled();
  await expect(prompt).toBeFocused();
  await cdp.send('Input.insertText', { text: '日本' });
  await expect(prompt).toHaveValue('日本');
  await expect(prompt).toBeFocused();
  expect(await events.jsonValue()).toEqual(['compositionend']);
});

async function openExistingThreadWithHeldDraft(page: Page, text: string): Promise<void> {
  await heldNewTask(page);
  const prompt = page.locator('#prompt');
  const row = (id: string) => page.locator(`#navigation .task-item[data-id="${id}"]`);
  await expect(prompt).toHaveAttribute('data-session-id', 'session-1');
  await prompt.fill(text);
  await row('session-2').click();
  await expect(prompt).toHaveAttribute('data-session-id', 'session-2');
  await expect(prompt).toBeEditable();
  await page.evaluate(() => { (window as OpenThreadWindow).__holdOpenThread = 'session-1'; });
  await row('session-1').click();
  await page.waitForFunction(() => typeof (window as OpenThreadWindow).__releaseOpenThread === 'function');
  await expect(prompt).toHaveAttribute('data-session-id', 'session-1');
  await expect(prompt).toBeEditable();
  await expect(prompt).toHaveValue(text);
  await prompt.focus();
  await prompt.evaluate(field => {
    const input = field as HTMLTextAreaElement;
    input.setSelectionRange(input.value.length, input.value.length);
  });
  expect(await page.evaluate(() => localStorage.getItem('pandacode.restoringThread'))).toBe('session-1');
}

async function finishHeldExistingThread(page: Page): Promise<void> {
  await page.evaluate(() => {
    const w = window as OpenThreadWindow;
    delete w.__holdOpenThread;
    w.__releaseOpenThread!();
  });
  await expect.poll(() => page.evaluate(() => localStorage.getItem('pandacode.restoringThread'))).toBeNull();
}

test('opening an existing task keeps a newer caret move while open_thread is held', async ({ page }) => {
  const text = 'abcdefghijklmnopqrstuvwxyz0123456789';
  await openExistingThreadWithHeldDraft(page, text);
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeFocused();
  await page.keyboard.press('ArrowLeft');
  const caret = () => prompt.evaluate(node => {
    const field = node as HTMLTextAreaElement;
    return { start: field.selectionStart, end: field.selectionEnd, direction: field.selectionDirection };
  });
  const moved = await caret();
  expect(moved).toMatchObject({ start: 35, end: 35 });
  await finishHeldExistingThread(page);
  await expect(prompt).toBeFocused();
  expect(await caret()).toEqual(moved);
});

test('opening an existing task keeps every keystroke while it waits for open_thread', async ({ page }) => {
  await openExistingThreadWithHeldDraft(page, 'before ');
  const prompt = page.locator('#prompt'), send = page.getByRole('button', { name: 'Send message', exact: true });
  await expect(prompt).toBeFocused();
  await page.keyboard.type('during');
  await expect(prompt).toBeFocused();
  await expect(prompt).toHaveValue('before during');
  expect(await sent(page)).toEqual([]);
  await finishHeldExistingThread(page);
  await expect(prompt).toHaveValue('before during');
  await expect(send).toBeEnabled();
  await page.keyboard.press('Enter');
  await expect.poll(() => sent(page)).toEqual([{ sessionId: 'session-1', text: 'before during' }]);
  await expect(prompt).toBeFocused();
});

test('Enter during New task creation leaves replacement text unsent', async ({ page }) => {
  await heldNewTask(page);
  await startHeldDraft(page);
  const prompt = page.locator('#prompt');
  await prompt.fill('first');
  await page.keyboard.press('Enter');
  await prompt.fill('second');
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  await expect(prompt).toHaveValue('second');
  expect(await sent(page)).toEqual([]);
});

test('a failed New task creation leaves focus in the sidebar filter', async ({ page }) => {
  await heldNewTask(page);
  await startHeldDraft(page);
  const filter = page.locator('#sidebar-filter');
  await filter.click();
  await page.evaluate(() => (window as BootWindow).__releaseDraft!('Could not create task'));
  await expect(page.locator('#toast')).toContainText('Could not create task');
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
  await expect(page.locator('#prompt')).toBeEnabled();
  await expect(filter).toBeFocused();
  await page.keyboard.type('find a task');
  await expect(filter).toHaveValue('find a task');
});

test('Cmd+N hydration keeps focus on the control reached by Tab', async ({ page, browserName }) => {
  await heldNewTask(page);
  await startHeldDraft(page);
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeFocused();
  // On macOS, WebKit uses Option+Tab to include buttons in the focus order.
  await page.keyboard.press(browserName === 'webkit' ? 'Alt+Tab' : 'Tab');
  const attach = page.getByRole('button', { name: 'Attach files for context' });
  await expect(attach).toBeFocused();
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  await expect(prompt).toBeEnabled();
  await expect(attach).toBeFocused();
});

test('the first Cmd+N frame and hydrated prompt have the same geometry', async ({ page }) => {
  await heldNewTask(page);
  const pending = await page.evaluate(() => new Promise<{ x: number; y: number; width: number; id?: string }>(resolve => {
    document.querySelector<HTMLElement>('.sidebar-actions .new-task-button')!.click();
    requestAnimationFrame(() => {
      const field = document.querySelector<HTMLTextAreaElement>('#prompt')!;
      const { x, y, width } = field.getBoundingClientRect();
      resolve({ x, y, width, id: field.dataset.sessionId });
    });
  }));
  expect(pending.id).toMatch(/^pending-draft:/);
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseDraft)).toBe('function');
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  const prompt = page.locator('#prompt');
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  const hydrated = await prompt.evaluate(field => {
    const { x, y, width } = field.getBoundingClientRect();
    return { x, y, width };
  });
  expect(Math.abs(pending.x - hydrated.x), 'horizontal position').toBeLessThanOrEqual(1);
  expect(Math.abs(pending.y - hydrated.y), 'vertical position').toBeLessThanOrEqual(1);
  expect(Math.abs(pending.width - hydrated.width), 'width').toBeLessThanOrEqual(1);
});

for (const trigger of ['shortcut', 'button'] as const) {
  test(`Cmd+N binds voice dictation before its first paint via ${trigger} and survives hydration`, async ({ page }) => {
    await heldNewTask(page, '/?voice=delayed');
    const started = await page.evaluate(mode => new Promise<{ sessionId: string; focused: boolean }>(resolve => {
      document.querySelector<HTMLElement>('.sidebar-actions .new-task-button')!.click();
      // Run on the first frame, before afterDraftPaint's second rAF invokes renderComposer().
      requestAnimationFrame(() => {
        const field = document.querySelector<HTMLTextAreaElement>('#prompt');
        const sessionId = field?.dataset.sessionId ?? '';
        if (mode === 'shortcut') {
          field?.dispatchEvent(new KeyboardEvent('keydown', { key: 'd', metaKey: true, shiftKey: true, bubbles: true, cancelable: true }));
        } else {
          document.querySelector<HTMLElement>('#composer [data-voice="toggle"]')?.click();
        }
        resolve({ sessionId, focused: document.activeElement === field });
      });
    }), trigger);
    expect(started).toEqual({ sessionId: expect.stringMatching(/^pending-draft:/), focused: true });
    await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseDraft)).toBe('function');
    await expect(voicePill(page)).toHaveAttribute('data-phase', 'recording');
    await expect(page.locator('#composer')).toHaveAttribute('data-voice-locked', '');
    await expect(page.locator('#prompt')).toHaveAttribute('readonly', '');
    await page.evaluate(() => (window as BootWindow).__releaseDraft!());
    const field = page.locator('#prompt');
    await expect(field).not.toHaveAttribute('data-session-id', /^pending-draft:/);
    await expect(voicePill(page)).toHaveAttribute('data-phase', 'recording');
    expect((await voiceCalls(page)).filter((entry: { command: string }) => entry.command === 'voice_cancel')).toEqual([]);
    await page.keyboard.press('Enter');
    await expect(voicePill(page)).toHaveAttribute('data-phase', 'transcribing');
    await releaseVoice(page);
    await expect(field).toHaveValue('A dictated draft.');
  });
}

test('leaving New task\'s untouched draft before create_session answers discards the created one', async ({ page }) => {
  test.setTimeout(30_000);
  await heldNewTask(page);
  await page.locator('.sidebar-actions .new-task-button').click();
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseDraft), { message: 'create_session is out' }).toBe('function');
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-2');
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__discarded ?? []), { timeout: 10_000 }).toHaveLength(1);
  const [discarded] = await page.evaluate(() => (window as BootWindow).__discarded ?? []);
  expect(discarded).not.toMatch(/^pending-draft:/);
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-2');
});

type PendingIpcWindow = BootWindow & { __ipcCalls?: { command: string; sessionId?: unknown }[] };
async function recordPendingDraftIpc(page: Page): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /if \(command\.startsWith\(["']voice_["']\)\)/;
    expect(source).toMatch(marker);
    const body = source
      .replace(marker, '(window.__ipcCalls ??= []).push({ command, sessionId: args?.sessionId ?? args?.input?.sessionId }); $&')
      .replace(/case ["']create_session["']\s*:\s*\{/, '$& window.__drafts = (window.__drafts ?? 0) + 1; if (window.__holdDraft) { const error = await new Promise(resolve => { window.__releaseDraft = resolve; }); if (error) throw new Error(error); }');
    await route.fulfill({ response, body: previewBody(body) });
  });
}

test('Cmd+N Permissions click waits for the saved draft and uses its session ID', async ({ page }) => {
  await recordPendingDraftIpc(page);
  await page.goto('/');
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 10_000 });
  await page.evaluate(() => { (window as BootWindow).__holdDraft = true; });
  await page.locator('.sidebar-actions .new-task-button').click();
  const prompt = page.locator('#prompt');
  await expect(prompt).toHaveAttribute('data-session-id', /^pending-draft:/);
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseDraft)).toBe('function');

  await page.locator('#mode-picker-trigger').click();
  const permissions = page.getByRole('dialog', { name: 'Permissions', exact: true });
  await expect(permissions).toBeHidden();
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  await expect(permissions).toBeVisible();
  await permissions.getByRole('menuitemradio', { name: /Plan mode/ }).click();
  await expect(page.locator('#mode-picker-trigger')).toContainText('Plan mode');

  const calls = await page.evaluate(() => (window as PendingIpcWindow).__ipcCalls ?? []);
  expect(calls.filter(entry => entry.command === 'update_session')).toEqual([{ command: 'update_session', sessionId: await promptSession(page) }]);
  expect(calls.filter(entry => typeof entry.sessionId === 'string' && entry.sessionId.startsWith('pending-draft:'))).toEqual([]);
});

test('Cmd+N cancels Attach → Workflow recipes when the user switches threads during creation', async ({ page }) => {
  await recordPendingDraftIpc(page);
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled();
  await page.evaluate(() => { (window as BootWindow).__holdDraft = true; });
  await startHeldDraft(page);
  await page.getByRole('button', { name: 'Attach files for context' }).click();
  await page.getByRole('menuitem', { name: /Workflow recipes/ }).click();
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-2');

  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');
  // Drain the recipes import as well as create_session so a late modal would be visible here.
  await page.evaluate(() => import('/src/recipes.ts').then(() => undefined));
  await expect(page.getByRole('dialog', { name: 'Workflow recipes' })).toBeHidden();
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-2');
});

test('Cmd+N Attach → Schedule a wake-up waits for the saved draft', async ({ page }) => {
  await recordPendingDraftIpc(page);
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeEnabled();
  await page.evaluate(() => { (window as BootWindow).__holdDraft = true; });
  await startHeldDraft(page);
  await page.getByRole('button', { name: 'Attach files for context' }).click();
  await page.getByRole('menuitem', { name: /Schedule a wake-up/ }).click();
  const wake = page.getByRole('dialog', { name: 'Wake this thread later' });
  await expect(wake).toBeHidden();

  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(wake).toBeVisible();
  const sessionId = await promptSession(page);
  expect(sessionId).not.toMatch(/^pending-draft:/);
  await wake.getByRole('button', { name: 'Schedule', exact: true }).click();
  await expect(wake).toBeHidden();
  const calls = await page.evaluate(() => (window as PendingIpcWindow).__ipcCalls ?? []);
  expect(calls.filter(entry => entry.command === 'schedule_create')).toEqual([{ command: 'schedule_create', sessionId }]);
  expect(calls.filter(entry => typeof entry.sessionId === 'string' && entry.sessionId.startsWith('pending-draft:'))).toEqual([]);
});

for (const switchThread of [false, true]) {
  test(`Cmd+N command palette wake-up ${switchThread ? 'cancels when switching threads' : 'waits for the saved draft'}`, async ({ page }) => {
    await recordPendingDraftIpc(page);
    await page.goto('/');
    const prompt = page.locator('#prompt');
    await expect(prompt).toBeEnabled();
    await page.evaluate(() => { (window as BootWindow).__holdDraft = true; });
    await startHeldDraft(page);

    await page.keyboard.press('ControlOrMeta+k');
    await page.locator('#command-query').fill('Schedule a wake-up');
    await page.getByRole('button', { name: 'Schedule a wake-up…', exact: true }).click();
    await expect(page.getByRole('dialog', { name: 'Go to anything' })).toBeHidden();
    const wake = page.getByRole('dialog', { name: 'Wake this thread later' });
    await expect(wake).toBeHidden();

    if (switchThread) {
      await page.locator('#navigation .task-item[data-id="session-2"]').click();
      await expect(prompt).toHaveAttribute('data-session-id', 'session-2');
    }
    await page.evaluate(() => (window as BootWindow).__releaseDraft!());
    await expect(page.locator('.sidebar-actions .new-task-button')).not.toHaveAttribute('aria-busy', 'true');

    let scheduledSession: string | null = null;
    if (switchThread) {
      await expect(wake).toBeHidden();
      await expect(prompt).toHaveAttribute('data-session-id', 'session-2');
    } else {
      await expect(wake).toBeVisible();
      await expect(prompt).toHaveAttribute('data-session-id', /^(?!pending-draft:|session-1$).+/);
      scheduledSession = await promptSession(page);
      await wake.getByRole('button', { name: 'Schedule', exact: true }).click();
      await expect(wake).toBeHidden();
    }
    const calls = await page.evaluate(() => (window as PendingIpcWindow).__ipcCalls ?? []);
    expect(calls.filter(entry => entry.command === 'schedule_create')).toEqual(scheduledSession ? [{ command: 'schedule_create', sessionId: scheduledSession }] : []);
    expect(calls.filter(entry => typeof entry.sessionId === 'string' && entry.sessionId.startsWith('pending-draft:'))).toEqual([]);
  });
}

test('Cmd+N held past two frames never leaks pending-draft sessionId to IPC or shows Task not found', async ({ page }) => {
  test.setTimeout(30_000);
  const pageErrors: string[] = [];
  page.on('pageerror', error => pageErrors.push(error.message));
  await recordPendingDraftIpc(page);
  await page.goto('/');
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 10_000 });
  // Confirm preview validation rejects unknown sessionId for list_files and search_files like native Rust.
  const previewValidation = await page.evaluate(async () => {
    const { invoke } = await import('/src/preview.ts');
    const errs: string[] = [];
    for (const [cmd, args] of [['list_files', { projectId: 'project-1', sessionId: 'pending-draft:99', path: '' }], ['search_files', { projectId: 'project-1', sessionId: 'pending-draft:99', query: 'pack', limit: 10 }]] as const) {
      try { await invoke(cmd, args); errs.push('ok'); } catch (e) { errs.push((e as Error).message); }
    }
    return errs;
  });
  expect(previewValidation).toEqual(['Task not found.', 'Task not found.']);

  await page.evaluate(() => {
    const w = window as PendingIpcWindow;
    w.__ipcCalls = [];
    w.__holdDraft = true;
  });
  await page.keyboard.press('ControlOrMeta+n');
  const prompt = page.locator('#prompt');
  await expect(prompt).toHaveAttribute('data-session-id', /^pending-draft:/);
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseDraft)).toBe('function');
  // Wait past 2+ animation frames so afterDraftPaint runs refreshInspectorIfStale, renderInspector and renderComposer.
  await page.evaluate(() => new Promise<void>(resolve => {
    let frames = 0;
    const step = () => { if (++frames >= 4) resolve(); else requestAnimationFrame(step); };
    requestAnimationFrame(step);
  }));
  // Trigger inspector refresh explicitly while create_session is still pending.
  const refresh = page.locator('#inspector-refresh');
  if (await refresh.isVisible()) await refresh.click();
  // Trigger @ file mention while pending: search_files runs against project root with no pending-draft sessionId.
  await prompt.focus();
  await prompt.fill('@pack');
  const mentionMenu = page.locator('.file-mention-menu:not([aria-hidden="true"])');
  await expect(mentionMenu).toBeVisible({ timeout: 10_000 });
  await expect(mentionMenu).toContainText('package.json');
  await page.keyboard.press('Escape');
  // Trigger / slash command while pending: slashPicker defers list_slash_commands until hydrated.
  await prompt.fill('/');
  await expect(page.locator('.slash-menu:not([aria-hidden="true"])')).toBeVisible({ timeout: 10_000 });
  // Trigger Attach -> Project files while pending.
  await page.getByRole('button', { name: 'Attach files for context', exact: true }).click();
  await page.getByRole('menuitem', { name: 'Project files', exact: true }).click();
  await expect(page.getByRole('button', { name: 'Attach package.json', exact: true })).toBeVisible({ timeout: 10_000 });
  // Trigger toolbar actions while pending: #branch-chip (if present), Worktree, Council, and Token Saver must not leak pending-draft:*.
  const branchChip = page.locator('#branch-chip');
  if (await branchChip.isVisible()) {
    await branchChip.click();
    await expect(page.getByRole('dialog', { name: 'Branch and worktree', exact: true })).toHaveCount(0);
  }
  await page.locator('.composer-council-button').click();
  await expect(page.locator('.council-panel')).toHaveCount(0);
  await page.locator('.composer-saver-button').click();
  await expect(page.locator('.saver-panel')).toHaveCount(0);
  // Trigger Worktree via command palette while pending.
  await page.keyboard.press('ControlOrMeta+k');
  const commandSearch = page.locator('#command-query');
  await expect(commandSearch).toBeVisible({ timeout: 5_000 });
  await commandSearch.fill('Create worktree');
  await page.locator('#command-results button[data-action="worktree"]').click();
  await expect(page.locator('#worktree-form')).toHaveCount(0);
  await page.keyboard.press('Escape');

  const { pendingLeaks, searchFilesCalled, tokenSaverLeaked } = await page.evaluate(() => {
    const calls = (window as PendingIpcWindow).__ipcCalls ?? [];
    const saverRaw = localStorage.getItem('pandacode.tokenSaver') ?? '';
    return {
      pendingLeaks: calls.filter(entry => typeof entry.sessionId === 'string' && entry.sessionId.startsWith('pending-draft:')),
      searchFilesCalled: calls.some(entry => entry.command === 'search_files' && entry.sessionId === undefined),
      tokenSaverLeaked: saverRaw.includes('pending-draft:'),
    };
  });
  expect(searchFilesCalled, 'search_files ran against the project root').toBe(true);
  expect(tokenSaverLeaked, 'token saver must not store pending-draft state').toBe(false);
  expect(pendingLeaks, 'no native IPC call may carry a pending-draft sessionId').toEqual([]);
  await expect(page.locator('#toast')).not.toContainText(/Task not found|The team could not start/i);
  await expect(page.locator('#composer-live')).not.toContainText(/Task not found|The team could not start/i);
  await expect(page.locator('#inspector-content')).not.toContainText(/Task not found|The team could not start/i);
  expect(pageErrors).toEqual([]);

  // Release create_session and confirm clean hydration.
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/, { timeout: 10_000 });
  const leaksAfter = await page.evaluate(() =>
    ((window as PendingIpcWindow).__ipcCalls ?? []).filter(entry => typeof entry.sessionId === 'string' && entry.sessionId.startsWith('pending-draft:'))
  );
  expect(leaksAfter).toEqual([]);
  await expect(page.locator('#toast')).not.toContainText(/Task not found|The team could not start/i);
  await expect(page.locator('#composer-live')).not.toContainText(/Task not found|The team could not start/i);
  expect(pageErrors).toEqual([]);
});
