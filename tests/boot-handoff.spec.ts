import { expect, test, type Page } from '@playwright/test';

test('workspace reads start before native commit, then the latest launch draft goes to the queued New task', async ({ page }) => {
  await page.addInitScript(() => {
    const launch = Object.assign(window, {
      __pandacodeNativeBoot: true,
      __nativeBootCalls: [] as string[],
      __releaseNativeCommit: undefined as (() => void) | undefined,
    });
    localStorage.setItem('pandacode.openThread', 'session-1');
    const previewUrl = new URL('/src/preview.ts', location.origin).href;
    const preview = (): Promise<typeof import('../src/preview')> => import(previewUrl);
    const callbacks = new Map<number, (event: { payload: unknown }) => void>();
    const snapshot = {
      token: 'launch', revision: 1, text: 'Keep this launch draft', start: 5, end: 10,
      direction: 'backward', focused: true, sendQueued: false, newTaskQueued: false, composing: false, detached: false,
    };
    Object.assign(window, { __TAURI_INTERNALS__: {
      metadata: { currentWindow: { label: 'main' }, currentWebview: { label: 'main' } },
      transformCallback(callback: (event: { payload: unknown }) => void) {
        const id = callbacks.size + 1;
        callbacks.set(id, callback);
        return id;
      },
      async invoke(command: string, args: { event: string; handler: number; revision: number }) {
        launch.__nativeBootCalls.push(command === 'plugin:event|listen' ? args.event : command);
        switch (command) {
          case 'native_boot_read': return snapshot;
          case 'native_boot_commit':
            if (args.revision === 2) return true;
            await new Promise<void>(resolve => { launch.__releaseNativeCommit = resolve; });
            return { committed: false, snapshot: { ...snapshot, revision: 2, sendQueued: true, newTaskQueued: true } };
          case 'plugin:event|listen':
            (await preview()).listen(args.event, payload => callbacks.get(args.handler)?.({ payload }));
            return args.handler;
          case 'plugin:event|emit': return null;
          default: return (await preview()).invoke(command, args);
        }
      },
    } });
  });

  await page.goto('/', { waitUntil: 'domcontentloaded' });
  const boot = page.locator('#boot-composer #boot-prompt');
  await expect(boot).toHaveValue('Keep this launch draft');
  await page.waitForFunction(() => typeof (window as NativeLaunchWindow).__releaseNativeCommit === 'function');
  await expect.poll(() => page.evaluate(() => (window as NativeLaunchWindow).__nativeBootCalls)).toEqual(
    expect.arrayContaining(['agent-event', 'crash_recovery_take', 'bootstrap_state']),
  );
  await expect(boot).toBeFocused();
  await expect(page.locator('#composer-area #prompt')).toHaveCount(0);
  const pending = await page.evaluate(() => ({
    calls: (window as NativeLaunchWindow).__nativeBootCalls,
    entryOwnsEnter: Boolean((window as NativeLaunchWindow).__bootEnter),
  }));
  expect(pending.entryOwnsEnter).toBe(true);
  expect(pending.calls).not.toContain('create_session');

  await page.evaluate(() => (window as NativeLaunchWindow).__releaseNativeCommit());
  await expect(page.locator('#boot-prompt')).toHaveCount(0);
  await expect(page.locator('#transcript .user-message')).toContainText('Keep this launch draft');
  await expect(page.locator('#prompt')).not.toHaveAttribute('data-session-id', 'session-1');
});

type NativeLaunchWindow = Window & {
  __nativeBootCalls: string[];
  __releaseNativeCommit: () => void;
  __bootEnter?: unknown;
};

test('optional controls fill the first composer without replacing its focused prompt or selection', async ({ page }) => {
  const { promise, resolve } = Promise.withResolvers<void>();
  await page.route(/\/src\/(?:council-panel|token-saver-panel|worktrees)\.ts(?:\?.*)?$/, async route => {
    await promise;
    await route.continue();
  });
  await page.goto('/', { waitUntil: 'domcontentloaded' });
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeEnabled();
  const controls = page.locator('#branch-chip, .composer-council-button, .composer-saver-button');
  await expect(controls).toHaveCount(0);
  await prompt.fill('Keep this draft and selection');
  await prompt.evaluate(field => field.setSelectionRange(5, 15, 'backward'));
  const original = await prompt.elementHandle();

  resolve();
  await expect(controls).toHaveCount(3);
  await expect(prompt).toBeFocused();
  await expect(prompt).toHaveValue('Keep this draft and selection');
  expect(await prompt.evaluate((field, previous) => ({
    same: field === previous, start: field.selectionStart, end: field.selectionEnd, direction: field.selectionDirection,
  }), original)).toEqual({ same: true, start: 5, end: 15, direction: 'backward' });
});

type LaunchWindow = Window & {
  __releaseMain: () => void;
  __releaseBootstrap: () => void;
  __saveMirrorReply: () => void;
};

async function holdBootstrap(page: Page): Promise<void> {
  await page.addInitScript(() => localStorage.setItem('pandacode.openThread', 'session-1'));
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = 'result = { projects: projectList, sessions: sessionList, queues,';
    expect(source).toContain(marker);
    await route.fulfill({ response, body: source.replace(marker, `
      window.__saveMirrorReply = () => {
        messages['session-1'].push({ id: 9001, sessionId: 'session-1', role: 'assistant',
          content: 'Reply saved during bootstrap', createdAt: Date.now() });
        emit('mirror-messages', { sessionId: 'session-1' });
      };
      await new Promise(resolve => { window.__releaseBootstrap = resolve; });
      ` + marker) });
  });
}

test('New task pressed during bootstrap owns the launch draft', async ({ page }) => {
  await holdBootstrap(page);
  await page.goto('/');
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
  await page.locator('button[data-action="new-task"]:visible').first().click();
  const launch = page.locator('#boot-prompt');
  await expect(launch).toBeFocused();
  await page.keyboard.type('Draft for the new task');
  await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap());
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  const prompt = page.locator('#prompt');
  await expect(prompt).not.toHaveAttribute('data-session-id', /^(pending-draft:|session-1$)/);
  await expect(prompt).toHaveValue('Draft for the new task');
  await page.locator('#navigation .task-item[data-id="session-1"]').click();
  await expect(prompt).toHaveValue('');
});

test('a mirror reply saved after the bootstrap read appears when the thread reopens', async ({ page }) => {
  await holdBootstrap(page);
  await page.goto('/');
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
  await page.evaluate(() => {
    const launch = window as LaunchWindow;
    launch.__saveMirrorReply();
    launch.__releaseBootstrap();
  });
  await expect(page.locator('#transcript')).toContainText('Reply saved during bootstrap');
});

test('IME commits once across the launch and workspace handoffs', async ({ page, browserName }) => {
  await holdBootstrap(page);
  await page.route(/\/src\/main\.ts(?:\?(?!boot-ime).*)?$/, route => route.fulfill({
    contentType: 'text/javascript',
    body: "await new Promise(resolve => { window.__releaseMain = resolve; }); await import('/src/main.ts?boot-ime');",
  }));
  await page.goto('/', { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseMain === 'function');
  const launch = page.locator('#boot-prompt');
  await expect(launch).toBeFocused();
  const original = await launch.elementHandle();
  const cdp = browserName === 'chromium' ? await page.context().newCDPSession(page) : undefined;
  if (cdp) {
    await cdp.send('Input.imeSetComposition', { text: 'にほ', selectionStart: 2, selectionEnd: 2 });
  } else {
    // WebKit has no CDP. Drive the composition lifecycle and simulate the committed editor value.
    await launch.evaluate(field => {
      field.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
      field.value = 'にほ';
    });
  }
  await expect(launch).toHaveValue('にほ');
  await page.evaluate(() => (window as LaunchWindow).__releaseMain());
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
  await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap());
  await expect(page.locator('#transcript .message').first()).toBeVisible();
  if (cdp) {
    await cdp.send('Input.insertText', { text: '日本' });
  } else {
    await expect(launch).toBeFocused();
    await launch.evaluate(field => {
      field.value = '日本';
      field.dispatchEvent(new CompositionEvent('compositionend', { data: '日本', bubbles: true }));
      field.dispatchEvent(new InputEvent('input', { data: '日本', bubbles: true }));
    });
  }
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeFocused();
  await expect(prompt).toHaveValue('日本');
  expect(await prompt.evaluate((field, early) => field === early, original)).toBe(true);
});

test('renderPendingDraft respects bootPrompt.keepFor during active IME composition', async ({ page }) => {
  await page.route('**/pending-draft-ime-test', route => route.fulfill({
    contentType: 'text/html',
    body: '<div id="composer-area"></div><div id="boot-composer"><div class="composer"><textarea id="boot-prompt"></textarea></div></div>',
  }));
  await page.goto('/pending-draft-ime-test');
  const outcome = await page.evaluate(async () => {
    const { watchLaunchComposition } = await import('/src/startup/launch-input.ts');
    const { createBootPrompt } = await import('/src/boot-prompt.ts');
    const { createPendingDrafts } = await import('/src/pending-draft.ts');
    const area = document.querySelector<HTMLElement>('#composer-area')!;
    const bootEl = document.querySelector<HTMLTextAreaElement>('#boot-prompt')!;
    watchLaunchComposition(bootEl);
    bootEl.focus();

    let redraws = 0, drawComposerCalls = 0, adoptCalls = 0;
    const bootPrompt = createBootPrompt({
      composerArea: () => area,
      redraw: () => { redraws++; },
      prompt: () => document.querySelector<HTMLTextAreaElement>('#prompt'),
      saveDraft() {},
      pending: () => undefined,
      submit() {},
      fresh: () => true,
      booted: () => undefined,
    });
    bootPrompt.reserve();

    const state = {
      view: 'conversation', sharedChannelId: null, sessionId: 'session-1', generation: 1,
      sessions: [] as never[], drafts: new Map<string, string>(),
    };
    const drafts = createPendingDrafts({
      prefix: 'pending-draft:', state, isBotProject: () => false, deleted: () => false,
      taskCreation: () => undefined, threadLoading: () => false, session: () => undefined,
      promptField: () => document.querySelector<HTMLTextAreaElement>('#prompt'),
      run: () => {}, seedEmpty: () => {}, clearTeam: () => {}, select: async () => {},
      moveAttachments: () => {}, moveSideDraft: () => {}, paintChrome: () => {},
      resetView: () => {}, showWelcome: () => {},
      readBootCaret: () => bootPrompt.readCaret(),
      drawComposer: task => {
        drawComposerCalls++;
        area.innerHTML = `<form id="composer"><textarea id="prompt" data-session-id="${task.id}"></textarea></form>`;
      },
      adoptBootField: (caret, id, kept) => {
        adoptCalls++;
        return bootPrompt.adopt(caret as ReturnType<typeof bootPrompt.readCaret>, id, kept) !== undefined;
      },
      bindPrompt: () => {},
    });

    // Start IME composition on #boot-prompt, then bind and render a pending draft (Cmd+N during boot).
    bootEl.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
    bootEl.value = 'にほ';
    bootPrompt.bind('pending-draft:1');
    drafts.renderPendingDraft({ id: 'pending-draft:1' } as never);
    const midComposition = {
      bootConnected: bootEl.isConnected,
      bootStillInDom: document.querySelector('#boot-prompt') === bootEl,
      drawComposerCalls,
      adoptCalls,
      redraws,
    };

    // Once composition ends, bootPrompt triggers redraw so the composer can safely adopt #boot-prompt.
    bootEl.value = '日本';
    bootEl.dispatchEvent(new CompositionEvent('compositionend', { data: '日本', bubbles: true }));
    await new Promise(resolve => setTimeout(resolve, 20));
    return { midComposition, redrawsAfterEnd: redraws };
  });

  expect(outcome.midComposition).toEqual({
    bootConnected: true,
    bootStillInDom: true,
    drawComposerCalls: 0,
    adoptCalls: 0,
    redraws: 0,
  });
  expect(outcome.redrawsAfterEnd).toBe(1);
});

test('Cmd+N during boot keeps #boot-prompt intact mid-IME composition', async ({ page }) => {
  await holdBootstrap(page);
  await page.goto('/');
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
  const launch = page.locator('#boot-prompt');
  await expect(launch).toBeFocused();
  const original = await launch.elementHandle();
  await launch.evaluate(field => {
    field.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
    (field as HTMLTextAreaElement).value = 'にほ';
  });
  await page.keyboard.press('ControlOrMeta+n');
  await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap());
  await expect(launch).toBeVisible();
  await expect(launch).toBeFocused();
  await expect(launch).toHaveValue('にほ');
  await launch.evaluate(field => {
    (field as HTMLTextAreaElement).value = '日本';
    field.dispatchEvent(new CompositionEvent('compositionend', { data: '日本', bubbles: true }));
    field.dispatchEvent(new InputEvent('input', { data: '日本', bubbles: true }));
  });
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeFocused();
  await expect(prompt).toHaveValue('日本');
  expect(await prompt.evaluate((field, early) => field === early, original)).toBe(true);
});

test('Enter during launch announces polite status and Escape cancels the queued send while keeping text', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.project', 'project-1');
    localStorage.setItem('pandacode.openThread', 'unsent-project-draft');
    localStorage.setItem('pandacode.openNewTask', '1');
  });
  await page.route(/\/src\/main\.ts(?:\?(?!boot-cancel).*)?$/, route => route.fulfill({
    contentType: 'text/javascript',
    body: "await new Promise(resolve => { window.__releaseMain = resolve; }); await import('/src/main.ts?boot-cancel');",
  }));
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = 'result = { projects: projectList, sessions: sessionList, queues,';
    expect(source).toContain(marker);
    await route.fulfill({
      response,
      body: source.replace(marker, 'await new Promise(resolve => { window.__releaseBootstrap = resolve; }); ' + marker),
    });
  });

  await page.goto('/', { waitUntil: 'domcontentloaded' });
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseMain === 'function');

  const launch = page.locator('#boot-prompt');
  const status = page.locator('#boot-prompt-status');
  await expect(launch).toBeFocused();
  await expect(status).toHaveAttribute('role', 'status');
  await expect(status).toHaveAttribute('aria-live', 'polite');
  await expect(status).toHaveText('');

  // Phase 1: early Enter before main.ts loads (src/entry.ts).
  await page.keyboard.type('Draft kept on cancel');
  await page.keyboard.press('Enter');
  await expect(launch).toHaveJSProperty('readOnly', true);
  await expect(launch).toHaveAttribute('aria-busy', 'true');
  await expect(launch).toHaveAttribute('aria-describedby', /\bboot-prompt-status\b/);
  await expect(status).toHaveText('Sending when ready');

  // An IME Escape (isComposing or keyCode 229) must not cancel the queued send.
  await launch.evaluate(field => {
    field.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', isComposing: true, bubbles: true, cancelable: true }));
    const wkIme = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
    Object.defineProperty(wkIme, 'keyCode', { value: 229 });
    field.dispatchEvent(wkIme);
  });
  await expect(launch).toHaveJSProperty('readOnly', true);
  await expect(status).toHaveText('Sending when ready');

  // Escape cancels the queued send, clears readOnly/aria-busy and status, and keeps the text editable.
  await page.keyboard.press('Escape');
  await expect(launch).toHaveJSProperty('readOnly', false);
  await expect(launch).not.toHaveAttribute('aria-busy');
  await expect(launch).not.toHaveAttribute('data-send-queued');
  await expect(launch).not.toHaveAttribute('aria-describedby');
  await expect(status).toHaveText('');
  await expect(launch).toHaveValue('Draft kept on cancel');
  await page.keyboard.type(' + edited');
  await expect(launch).toHaveValue('Draft kept on cancel + edited');

  // Queue again before main.ts loads, then cancel while parked in boot-prompt.ts.
  await page.keyboard.press('Enter');
  await expect(launch).toHaveJSProperty('readOnly', true);
  await expect(status).toHaveText('Sending when ready');

  await page.evaluate(() => (window as LaunchWindow).__releaseMain());
  await page.waitForFunction(() => typeof (window as LaunchWindow).__releaseBootstrap === 'function');
  const parked = page.locator('#composer-area #boot-prompt');
  await expect(parked).toBeFocused();
  await expect(parked).toHaveJSProperty('readOnly', true);
  await expect(parked).toHaveAttribute('aria-busy', 'true');
  await expect(parked).toHaveAttribute('aria-describedby', /\bboot-prompt-status\b/);
  await expect(status).toHaveText('Sending when ready');

  // IME Escape in boot-prompt.ts must also be ignored.
  await parked.evaluate(field => {
    field.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', isComposing: true, bubbles: true, cancelable: true }));
    const wkIme = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true });
    Object.defineProperty(wkIme, 'keyCode', { value: 229 });
    field.dispatchEvent(wkIme);
  });
  await expect(parked).toHaveJSProperty('readOnly', true);

  await page.keyboard.press('Escape');
  await expect(parked).toHaveJSProperty('readOnly', false);
  await expect(parked).not.toHaveAttribute('aria-busy');
  await expect(parked).not.toHaveAttribute('aria-describedby');
  await expect(status).toHaveText('');
  await expect(parked).toHaveValue('Draft kept on cancel + edited');

  await page.evaluate(() => (window as LaunchWindow).__releaseBootstrap());
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeFocused();
  await expect(prompt).toHaveJSProperty('readOnly', false);
  await expect(prompt).not.toHaveAttribute('aria-busy');
  await expect(prompt).toHaveValue('Draft kept on cancel + edited');
  await page.waitForTimeout(200);
  await expect(page.locator('#transcript .user-message')).toHaveCount(0);
});

test('Escape cancels an adopted queued send before boot settles, and releasing or disconnecting clears launchComposition', async ({ page }) => {
  await page.route('**/boot-composition-and-cancel-test', route => route.fulfill({
    contentType: 'text/html',
    body: '<div id="composer-area"></div><div id="boot-composer"><div class="composer"><textarea id="boot-prompt"></textarea></div></div>',
  }));
  await page.goto('/boot-composition-and-cancel-test');

  const outcome = await page.evaluate(async () => {
    const { launchComposition, releaseLaunchComposition, watchLaunchComposition } = await import('/src/startup/launch-input.ts');
    const { createBootPrompt } = await import('/src/boot-prompt.ts');
    const area = document.querySelector<HTMLElement>('#composer-area')!;

    // 1. drop() / releaseLaunchComposition() mid-composition resolves and clears launchComposition().
    const firstBoot = document.querySelector<HTMLTextAreaElement>('#boot-prompt')!;
    watchLaunchComposition(firstBoot);
    let submitted = 0;
    const firstPrompt = createBootPrompt({
      composerArea: () => area,
      redraw() {},
      prompt: () => null,
      saveDraft() {},
      pending: () => undefined,
      submit: () => { submitted++; },
      fresh: () => true,
      booted: () => undefined,
    });
    firstBoot.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
    const inFlightDrop = launchComposition();
    const truthyBeforeDrop = Boolean(inFlightDrop);
    let resolvedOnDrop = false;
    void inFlightDrop?.then(() => { resolvedOnDrop = true; });
    firstPrompt.drop();
    await Promise.resolve();
    const afterDrop = { truthyBeforeDrop, stillComposing: Boolean(launchComposition()), resolvedOnDrop };

    // 2. Disconnecting the watched textarea mid-composition also resolves and clears launchComposition().
    const detachWrap = document.createElement('div');
    detachWrap.innerHTML = '<textarea id="detach-boot"></textarea>';
    document.body.append(detachWrap);
    const detachField = detachWrap.querySelector<HTMLTextAreaElement>('#detach-boot')!;
    watchLaunchComposition(detachField);
    detachField.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }));
    const inFlightDisconnect = launchComposition();
    const truthyBeforeDisconnect = Boolean(inFlightDisconnect);
    let resolvedOnDisconnect = false;
    void inFlightDisconnect?.then(() => { resolvedOnDisconnect = true; });
    detachWrap.remove();
    await Promise.resolve();
    await Promise.resolve();
    const afterDisconnect = {
      truthyBeforeDisconnect,
      stillComposing: Boolean(launchComposition()),
      resolvedOnDisconnect,
    };
    releaseLaunchComposition();

    // 3. Escape cancels an adopted queued send while host.booted() is still pending.
    const bootWrap = document.createElement('div');
    bootWrap.id = 'boot-composer';
    bootWrap.innerHTML = '<div class="composer"><textarea id="boot-prompt"></textarea></div>';
    document.body.append(bootWrap);
    const bootEl = bootWrap.querySelector<HTMLTextAreaElement>('#boot-prompt')!;
    watchLaunchComposition(bootEl);

    let releaseBoot!: () => void;
    const booted = new Promise<void>(resolve => { releaseBoot = resolve; });
    const bootPrompt = createBootPrompt({
      composerArea: () => area,
      redraw() {},
      prompt: () => document.querySelector<HTMLTextAreaElement>('#prompt'),
      saveDraft() {},
      pending: () => undefined,
      submit: () => { submitted++; },
      fresh: () => true,
      booted: () => booted,
    });
    bootEl.value = 'Cancel after adopt';
    bootEl.focus();
    bootEl.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    const statusTextOnQueue = document.getElementById('boot-prompt-status')?.textContent ?? '';

    const caret = bootPrompt.readCaret();
    area.innerHTML = '<form id="composer"><textarea id="prompt" data-session-id="draft-1"></textarea></form>';
    bootPrompt.adopt(caret, 'draft-1', '');
    const adopted = document.querySelector<HTMLTextAreaElement>('#prompt')!;
    const statusTextAfterAdopt = document.getElementById('boot-prompt-status')?.textContent ?? '';
    adopted.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
    const unlockedOnEscape = {
      readOnly: adopted.readOnly,
      ariaBusy: adopted.getAttribute('aria-busy'),
      value: adopted.value,
      statusPresent: Boolean(document.getElementById('boot-prompt-status')?.textContent),
    };
    releaseBoot();
    await booted;
    await new Promise<void>(resolve => queueMicrotask(() => queueMicrotask(resolve)));

    return {
      afterDrop,
      afterDisconnect,
      statusTextOnQueue,
      statusTextAfterAdopt,
      unlockedOnEscape,
      submitted,
    };
  });

  expect(outcome.afterDrop).toEqual({ truthyBeforeDrop: true, stillComposing: false, resolvedOnDrop: true });
  expect(outcome.afterDisconnect).toEqual({ truthyBeforeDisconnect: true, stillComposing: false, resolvedOnDisconnect: true });
  expect(outcome.statusTextOnQueue).toBe('Sending when ready');
  expect(outcome.statusTextAfterAdopt).toBe('Sending when ready');
  expect(outcome.unlockedOnEscape).toEqual({
    readOnly: false,
    ariaBusy: null,
    value: 'Cancel after adopt',
    statusPresent: false,
  });
  expect(outcome.submitted).toBe(0);
});
