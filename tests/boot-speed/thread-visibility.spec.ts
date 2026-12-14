import { expect, test, type WebSocketRoute } from '@playwright/test';
import { type BootWindow, type HintWindow, hints, enableClaudeWarmup, heldNewTask } from './helpers';

test('the composer has the keyboard as soon as the first thread paints', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 10_000 });
  await expect(page.locator('#prompt')).toBeFocused();
  await page.keyboard.type('typed at once');
  await expect(page.locator('#prompt')).toHaveValue(/typed at once$/);
});

test('warm Cmd+N defers idle wake and keeps the prompt, welcome and model control through binding', async ({ page }) => {
  await heldNewTask(page);
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeFocused();
  await expect(page.locator('#navigation .task-item.selected[aria-current="page"]')).toHaveCount(1);
  const firstPaint = await page.evaluateHandle(() => {
    const field = document.querySelector<HTMLTextAreaElement>('#prompt')!;
    const nav = document.querySelector('#navigation')!;
    const selected = nav.querySelector('.task-item.selected')!;
    const filter = document.querySelector<HTMLInputElement>('#sidebar-filter')!;
    nav.scrollTop = 0;
    window.dispatchEvent(new Event('pandacode:memory-shed'));
    const deselected = new Promise(resolve => {
      const observer = new MutationObserver(() => {
        observer.disconnect();
        resolve({
          connected: selected.isConnected,
          selected: selected.classList.contains('selected'),
          current: selected.hasAttribute('aria-current'),
          filter: filter.value,
        });
      });
      observer.observe(selected, { attributeFilter: ['aria-current'] });
    });
    const firstFrame = new Promise(resolve => {
      document.addEventListener('keydown', function takeFrame(event) {
        if (event.code !== 'KeyN') return;
        document.removeEventListener('keydown', takeFrame);
        // A full redraw restores this DOM-only value from the sidebar state.
        filter.value = 'before redraw';
        requestAnimationFrame(() => resolve({
          idleShed: document.documentElement.hasAttribute('data-idle-shed'),
          focused: field.isConnected && document.activeElement === field,
          welcome: Boolean(document.querySelector('.new-task-welcome')),
        }));
      });
    });
    return { field, firstFrame, deselected };
  });
  await page.keyboard.down('ControlOrMeta');
  // Give a wake scheduled by the modifier time to run before pressing N.
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => setTimeout(resolve, 0))));
  await page.keyboard.press('n');
  await page.keyboard.up('ControlOrMeta');
  await expect(prompt).toHaveAttribute('data-session-id', /^pending-draft:/);
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseDraft)).toBe('function');
  await expect(page.locator('#navigation .task-item.selected, #navigation .task-item[aria-current]')).toHaveCount(0);
  expect(await firstPaint.evaluate(({ deselected }) => deselected)).toEqual({
    connected: true, selected: false, current: false, filter: 'before redraw',
  });
  expect(await firstPaint.evaluate(({ firstFrame }) => firstFrame)).toEqual({ idleShed: true, focused: true, welcome: true });
  await expect(page.locator('#sidebar-filter')).toHaveValue('');
  await expect(page.locator('html')).not.toHaveAttribute('data-idle-shed', '');
  await expect(page.locator('#navigation')).toHaveClass(/nav-parked/);
  const placeholder = await page.evaluateHandle(() => ({
    welcome: document.querySelector('.new-task-welcome'),
    model: document.querySelector('#model-picker-trigger'),
  }));
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  await expect.poll(async () => (await hints(page)).visible).toBe(await prompt.getAttribute('data-session-id'));
  expect(await firstPaint.evaluate(({ field }) => field.isConnected && document.activeElement === field)).toBe(true);
  expect(await placeholder.evaluate(({ welcome, model }) => ({
    welcome: welcome === document.querySelector('.new-task-welcome') && Boolean(welcome?.isConnected),
    model: model === document.querySelector('#model-picker-trigger') && Boolean(model?.isConnected),
  }))).toEqual({ welcome: true, model: true });
});

test('the open Claude thread pre-warms once before the first keystroke; typing and emptying the prompt keep it', async ({ page }) => {
  await enableClaudeWarmup(page);
  await page.goto('/');
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeEnabled({ timeout: 10_000 });
  const id = await prompt.getAttribute('data-session-id');
  await expect.poll(async () => (await hints(page)).visible, { message: 'the open thread is reported visible' }).toBe(id);
  await expect.poll(async () => (await hints(page)).prewarm, { message: 'warm with nothing typed' }).toEqual([id]);
  await prompt.fill('');
  await prompt.pressSequentially('abcd and more still typing');
  await page.waitForTimeout(250);
  expect((await hints(page)).prewarm, 'once per thread').toEqual([id]);
  await prompt.fill('');
  await page.waitForTimeout(250);
  expect((await hints(page)).cancelled, 'an emptied prompt is still sendable').toBe(0);
});

test('slash commands cancel an active Claude spare, and the next ordinary keystroke warms again', async ({ page }) => {
  await enableClaudeWarmup(page);
  await page.goto('/');
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeEnabled({ timeout: 10_000 });
  const id = await prompt.getAttribute('data-session-id');
  await expect.poll(async () => (await hints(page)).prewarm).toEqual([id]);
  await prompt.pressSequentially('  /compact', { delay: 25 });
  await expect(prompt).toHaveValue('  /compact');
  await expect.poll(async () => (await hints(page)).cancelled).toBe(1);
  await page.waitForTimeout(250);
  expect((await hints(page)).prewarm, 'a command never warms').toEqual([id]);

  await prompt.fill('Ordinary prompt');
  await expect.poll(async () => (await hints(page)).prewarm).toEqual([id, id]);
  await prompt.fill('/compact');
  await expect.poll(async () => (await hints(page)).cancelled).toBe(2);
  await page.waitForTimeout(250);
  expect((await hints(page)).prewarm).toEqual([id, id]);
});

test('Cmd+N Claude prewarm unavailable backs off during sustained typing and resets on model and thread changes', async ({ page }) => {
  await enableClaudeWarmup(page);
  await page.goto('/');
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeEnabled({ timeout: 25_000 });
  const original = (await prompt.getAttribute('data-session-id'))!;
  await expect.poll(async () => (await hints(page)).prewarm, { message: 'the open thread warms first' }).toEqual([original]);
  await page.evaluate(() => { (window as HintWindow).__previewHints!.prewarmRemainingMs = 0; });
  await page.keyboard.press('ControlOrMeta+n');
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  await expect(prompt).toHaveAttribute('data-session-id', /^(?!pending-draft:).+/);
  const draft = (await prompt.getAttribute('data-session-id'))!;
  expect(draft).not.toBe(original);
  // The boot thread's warm, then ⌘N's draft as soon as it is created, before anything is typed.
  const prewarms = async () => (await hints(page)).prewarm.slice(1);

  await expect.poll(prewarms).toEqual([draft]);
  await prompt.fill('Sustained typing');
  await prompt.pressSequentially(' continues here', { delay: 40 });
  expect(await prewarms(), 'an unavailable CLI is not probed again while typing').toEqual([draft]);

  await page.locator('#model-picker-trigger').click();
  const menu = page.locator('.model-menu');
  await menu.locator('[role="tab"][data-view="h:claude"]').click();
  await menu.locator('.model-menu-list [role="option"]:not([aria-current="true"]):not([disabled])').first().click();
  await expect(menu).toBeHidden();
  await prompt.pressSequentially('!');
  await expect.poll(prewarms).toEqual([draft, draft]);

  // Each thread opened warms itself: the original, then the kept draft ⌘N reopens; typing then asks nothing more.
  await page.locator(`#navigation .task-item[data-id="${original}"]`).click();
  await expect(prompt).toHaveAttribute('data-session-id', original);
  await expect.poll(prewarms).toEqual([draft, draft, original]);
  await page.keyboard.press('ControlOrMeta+n');
  await expect(prompt).toHaveAttribute('data-session-id', draft);
  await expect(prompt).toHaveValue('Sustained typing continues here!');
  await expect.poll(prewarms).toEqual([draft, draft, original, draft]);
  await prompt.pressSequentially('?');
  await page.waitForTimeout(250);
  expect(await prewarms()).toEqual([draft, draft, original, draft]);
});

test('a paste pre-warms at once', async ({ page }) => {
  await enableClaudeWarmup(page);
  await page.goto('/');
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeEnabled({ timeout: 10_000 });
  const id = await prompt.getAttribute('data-session-id');
  await prompt.evaluate(el => {
    const data = new DataTransfer(); data.setData('text/plain', 'pasted');
    el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
  });
  await expect.poll(async () => (await hints(page)).prewarm).toEqual([id]);
});

test('switching threads tells the native side which one is visible, and ⌃Tab steps threads from the prompt', async ({ page }) => {
  // ⌘⇧[ / ⌘⇧] stay inert while typing (sidebar-keyboard.spec.ts); ⌃Tab never edits text, so it works from the prompt.
  await page.goto('/');
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeFocused({ timeout: 10_000 });
  const first = await prompt.getAttribute('data-session-id');
  await expect.poll(async () => (await hints(page)).visible).toBe(first);
  const initialGeneration = (await hints(page)).visibleGeneration;
  expect(initialGeneration).toBeGreaterThan(0);
  await page.keyboard.press('Control+Tab');
  await expect(prompt).not.toHaveAttribute('data-session-id', first!);
  const second = await prompt.getAttribute('data-session-id');
  await expect.poll(async () => (await hints(page)).visible).toBe(second);
  const nextGeneration = (await hints(page)).visibleGeneration;
  expect(nextGeneration).toBeGreaterThan(initialGeneration!);
  await expect(prompt).toBeFocused();
  await page.keyboard.press('Control+Shift+Tab');
  await expect(prompt).toHaveAttribute('data-session-id', first!);
  await expect.poll(async () => (await hints(page)).visible).toBe(first);
  expect((await hints(page)).visibleGeneration).toBeGreaterThan(nextGeneration!);
});

test('visible session generations increase through same-millisecond switches and reloads', async ({ page }) => {
  const key = 'pandacode.visibleSessionGen';
  const time = Date.UTC(2026, 10, 25);
  const generation = () => hints(page).then(hint => hint.visibleGeneration);
  const expectGeneration = (expected: number) => expect.poll(generation, { timeout: 10_000 }).toBe(expected);
  // What each load inherits: the unloading page reports itself hidden first (an engine may skip that), so a reload
  // continues from the stored value. A load flagged with `clear` starts without one, as a new window would.
  await page.addInitScript(key => {
    if (sessionStorage.getItem('test.clearVisibleGen')) { sessionStorage.removeItem('test.clearVisibleGen'); sessionStorage.removeItem(key); }
    (window as Window & { __inheritedGen?: number }).__inheritedGen = Number(sessionStorage.getItem(key));
  }, key);
  const inherited = () => page.evaluate(() => (window as Window & { __inheritedGen?: number }).__inheritedGen!);
  await page.clock.setFixedTime(time);
  await page.goto('/');
  const prompt = page.locator('#prompt');
  await expect(prompt).toBeFocused({ timeout: 10_000 });
  await expectGeneration(time * 1000);

  await page.keyboard.press('Control+Tab');
  await expectGeneration(time * 1000 + 1);
  await page.keyboard.press('Control+Shift+Tab');
  const beforeReload = time * 1000 + 2;
  await expectGeneration(beforeReload);
  expect(await page.evaluate(key => sessionStorage.getItem(key), key)).toBe(String(beforeReload));

  await page.clock.setFixedTime(time - 10_000);
  await page.reload();
  const carried = await inherited();
  expect(carried).toBeGreaterThanOrEqual(beforeReload);
  expect(carried).toBeLessThanOrEqual(beforeReload + 1);
  // Boot reports once, from the inherited value: the clock went back, so it cannot seed past it.
  await expectGeneration(carried + 1);
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await page.evaluate(() => sessionStorage.setItem('test.clearVisibleGen', '1'));
  await page.clock.setFixedTime(time + 1);
  await page.reload();
  await expectGeneration((time + 1) * 1000);
});

test('web mode reports the visible main and side threads again on resync', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.inspector.tabs', JSON.stringify({ open: ['changes', 'btw'], selected: 'btw' }));
    localStorage.setItem('pandacode.btw', JSON.stringify({ 'session-1': { sideId: 'session-2', seenId: 0 } }));
    sessionStorage.setItem('pandacode.visibleViewerId', 'fallback-tab');
  });
  await page.route(url => url.pathname === '/', async route => {
    const response = await route.fetch();
    const body = (await response.text()).replace('<head>', '<head><meta name="pandacode-web" content="1">');
    await route.fulfill({ response, body });
  });
  await page.route('**/api/auth', route => route.fulfill({ status: 200, body: '' }));
  type Visibility = { sessionId: string | null; secondarySessionId: string | null; viewerId: string; generation: number };
  const reports: Visibility[] = [];
  await page.route('**/api/invoke', async route => {
    const { command, args } = route.request().postDataJSON();
    if (command === 'set_visible_session') {
      reports.push(args);
      await route.fulfill({ json: null });
      return;
    }
    const reply = await page.evaluate(async ([command, args]) => {
      const { invoke } = await import('/src/preview.ts');
      try { return { value: await invoke(command, args) }; }
      catch (error) { return { error: String((error as Error).message) }; }
    }, [command, args]);
    if (reply.error) await route.fulfill({ status: 400, json: { error: reply.error } });
    else await route.fulfill({ json: reply.value ?? null });
  });
  const sockets: WebSocketRoute[] = [];
  await page.routeWebSocket(/\/api\/events$/, socket => {
    socket.onMessage(message => {
      if (JSON.parse(String(message)).type === 'auth') sockets.push(socket);
    });
  });
  await page.goto('/#token=visibility-test');
  const latest = () => reports.at(-1);
  await expect.poll(latest, { timeout: 10_000 }).toEqual(expect.objectContaining({
    sessionId: 'session-1', secondarySessionId: 'session-2', viewerId: 'fallback-tab',
  }));
  const initial = latest()!;
  const expectResend = async (after: Visibility, viewerId = after.viewerId) => {
    await expect.poll(latest).toEqual({ ...after, viewerId, generation: expect.any(Number) });
    await expect.poll(() => latest()?.generation).toBeGreaterThan(after.generation);
    return latest()!;
  };
  await expect.poll(() => sockets.length).toBe(1);
  sockets[0].send(JSON.stringify({ type: 'ready', viewerId: 'ws-first' }));
  const authenticated = await expectResend(initial, 'ws-first');
  sockets[0].send(JSON.stringify({ type: 'lagged' }));
  const refreshed = await expectResend(authenticated);
  await sockets[0].close();
  await expect.poll(() => sockets.length).toBe(2);
  sockets[1].send(JSON.stringify({ type: 'ready', viewerId: 'ws-reconnected' }));
  await expectResend(refreshed, 'ws-reconnected');
  // Resync also refreshes thread data in the background as the test tears down.
  await page.unrouteAll({ behavior: 'ignoreErrors' });
});

test('changing mode or model on a prewarmed Claude draft re-prewarms promptly', async ({ page }) => {
  test.setTimeout(30_000);
  await enableClaudeWarmup(page);
  await page.goto('/');
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 10_000 });
  await page.keyboard.press('ControlOrMeta+n');
  const prompt = page.locator('#prompt');
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/, { timeout: 10_000 });
  const draftId = (await prompt.getAttribute('data-session-id'))!;
  const prewarmCount = () => page.evaluate(id => ((window as HintWindow).__previewHints?.prewarm ?? []).filter(entry => entry === id).length, draftId);

  await prompt.fill('hello world');
  await expect.poll(prewarmCount, { timeout: 5_000 }).toBe(1);

  // Changing permissions mode updates prewarmKey so continued typing re-prewarms without waiting 15 s.
  await page.locator('#mode-picker-trigger').click();
  await page.getByRole('dialog', { name: 'Permissions', exact: true }).getByRole('menuitemradio', { name: /Plan mode/ }).click();
  await expect(page.locator('#mode-picker-trigger')).toContainText('Plan mode');
  await prompt.focus();
  await prompt.type('!');
  await expect.poll(prewarmCount, { timeout: 5_000 }).toBe(2);

  // Changing model updates prewarmKey so continued typing re-prewarms promptly too.
  await page.locator('#model-picker-trigger').click();
  const menu = page.locator('.model-menu');
  await expect(menu).toBeVisible({ timeout: 10_000 });
  await menu.locator('[role="tab"][data-view="h:claude"]').click();
  const otherModel = menu.locator('.model-menu-list [role="option"]:not([aria-current="true"]):not([disabled])').first();
  await otherModel.click();
  await prompt.focus();
  await prompt.type('?');
  await expect.poll(prewarmCount, { timeout: 5_000 }).toBe(3);
});

test('surfaceStyles cache invalidates on #inspector attribute mutations and window resize', async ({ page }) => {
  await page.setViewportSize({ width: 1000, height: 700 });
  await page.route('**/visibility-cache-test', route => route.fulfill({
    contentType: 'text/html',
    body: `<!doctype html><style>
      #inspector[data-collapsed] { display: none; }
      @media (max-width: 700px) { .work-area > .conversation-pane { display: none; } }
    </style><div class="workspace"><main class="main-pane"><div class="work-area"><section class="conversation-pane"></section></div></main><aside id="inspector"><div id="inspector-content"><div class="btw-panel"></div></div></aside></div>`,
  }));
  await page.goto('/visibility-cache-test');

  const initial = await page.evaluate(async () => {
    const memory = await import('/src/transcript-view-memory.ts');
    const updates: string[][] = [];
    memory.observeThreadViews(document.querySelector<HTMLElement>('.work-area')!, () => {
      updates.push(memory.visibleThreads());
    });
    memory.notePaneSession('pane-1');
    memory.noteBtwSession('btw-1');
    (window as Window & { __visMem?: unknown }).__visMem = { memory, updates };
    // Prime surfaceStyles cache for both .conversation-pane and #inspector -> .btw-panel.
    return memory.visibleThreads();
  });
  expect(initial).toEqual(['btw-1', 'pane-1']);

  // Mutate an attribute on #inspector that hides it via CSS (not element.hidden/style.display).
  await page.evaluate(() => document.getElementById('inspector')!.setAttribute('data-collapsed', ''));
  await expect.poll(() => page.evaluate(() => (window as unknown as { __visMem: { memory: { visibleThreads(): string[] } } }).__visMem.memory.visibleThreads())).toEqual(['pane-1']);

  await page.evaluate(() => document.getElementById('inspector')!.removeAttribute('data-collapsed'));
  await expect.poll(() => page.evaluate(() => (window as unknown as { __visMem: { memory: { visibleThreads(): string[] } } }).__visMem.memory.visibleThreads())).toEqual(['btw-1', 'pane-1']);

  // Resize window across media query breakpoint without mutating DOM attributes.
  await page.setViewportSize({ width: 640, height: 700 });
  await expect.poll(() => page.evaluate(() => (window as unknown as { __visMem: { memory: { visibleThreads(): string[] } } }).__visMem.memory.visibleThreads())).toEqual(['btw-1']);

  await page.setViewportSize({ width: 1000, height: 700 });
  await expect.poll(() => page.evaluate(() => (window as unknown as { __visMem: { memory: { visibleThreads(): string[] } } }).__visMem.memory.visibleThreads())).toEqual(['btw-1', 'pane-1']);
});
