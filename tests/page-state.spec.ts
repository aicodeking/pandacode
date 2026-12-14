import { expect, test, type Page } from '@playwright/test';

async function showView(page: Page, name: string): Promise<void> {
  await page.getByRole('button', { name: /^Workspace view: / }).click();
  await page.getByRole('menuitemradio', { name, exact: true }).click();
}

async function holdRun(page: Page): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    expect(source).toContain('switch (command) {');
    await route.fulfill({ response, body: source.replace('switch (command) {', `
      if (command === 'send_message') {
        const s = session(args.sessionId);
        s.status = 'running'; s.taskStage = 'in_progress';
        (messages[s.id] ??= []).push({ id: ++id, sessionId: s.id, role: 'user', content: args.text, createdAt: Date.now() });
        window.__pageStateFinish = () => {
          messages[s.id].push({ id: ++id, sessionId: s.id, role: 'assistant', content: 'Streaming reply', createdAt: Date.now() });
          s.status = 'idle';
          agent({ sessionId: s.id, kind: 'done', text: '' });
        };
        agent({ sessionId: s.id, kind: 'text', text: 'Streaming reply' });
        return;
      }
      switch (command) {`) });
  });
  await page.addInitScript(() => localStorage.setItem('pandacode.openThread', 'session-1'));
  await page.goto('/');
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
  await expect(page.locator('#transcript .message').first()).toBeVisible();
}

test('page state: a visible /btw stream flattens glass while the main thread is idle', async ({ page }) => {
  await holdRun(page);
  const root = page.locator('html'), prompt = page.locator('#prompt');
  const sideText = page.locator('.btw-stream-region .live-text');
  await prompt.fill('/btw Work on a side question');
  await prompt.press('Enter');
  await expect(sideText).toHaveText('Streaming reply');
  await expect(page.locator('#transcript')).not.toHaveAttribute('data-running');
  await expect(root).toHaveAttribute('data-streaming', '');

  await page.getByRole('button', { name: 'Close side thread panel', exact: true }).click();
  await expect(sideText).toBeHidden();
  await expect(root).not.toHaveAttribute('data-streaming');
  await prompt.fill('/btw ');
  await prompt.press('Enter');
  await expect(sideText).toBeVisible();
  await expect(root).toHaveAttribute('data-streaming', '');

  await page.evaluate(() => (window as Window & { __pageStateFinish(): void }).__pageStateFinish());
  await expect(page.getByRole('button', { name: 'Send to side thread', exact: true })).toBeEnabled();
  await expect(root).not.toHaveAttribute('data-streaming');
});

test('page state: a background run leaves Board glass alone and restores on returning', async ({ page }) => {
  await holdRun(page);
  const root = page.locator('html');
  const transcript = page.locator('#transcript');
  await expect(transcript).toBeVisible();
  await page.locator('#prompt').fill('Keep this run active while switching views');
  await page.locator('#prompt').press('Enter');
  await expect(transcript).toHaveAttribute('data-running', '');
  await expect(root).toHaveAttribute('data-streaming', '');
  await showView(page, 'Board');
  await expect(page.locator('.conversation-pane')).toBeHidden();
  await expect(page.locator('.work-area > .thread-tile')).toHaveCount(0);
  await expect(transcript).toHaveAttribute('data-running', '');
  await expect(root).not.toHaveAttribute('data-streaming');
  // A visible side conversation still streams over the Board.
  await page.locator('[data-action="board-open"][data-id="session-1"]').click();
  await expect(transcript).toBeVisible();
  await expect(root).toHaveAttribute('data-streaming', '');
  await showView(page, 'Conversation');
  await expect(root).toHaveAttribute('data-streaming', '');
  await page.evaluate(() => (window as Window & { __pageStateFinish(): void }).__pageStateFinish());
  await expect(root).not.toHaveAttribute('data-streaming');
});

test('page state: only visible running tiles flatten glass', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('#transcript')).toBeVisible();
  await page.locator('.work-area').evaluate(area => {
    const tile = document.createElement('div');
    tile.className = 'thread-tile';
    tile.id = 'page-state-tile';
    tile.setAttribute('data-running', '');
    area.append(tile);
  });
  const root = page.locator('html'), tile = page.locator('#page-state-tile');
  await expect(root).toHaveAttribute('data-streaming', '');
  await tile.evaluate(node => { node.hidden = true; });
  await expect(root).not.toHaveAttribute('data-streaming');
  await tile.evaluate(node => { node.hidden = false; });
  await expect(root).toHaveAttribute('data-streaming', '');
  await page.locator('.workspace').evaluate(node => node.classList.add('settings-open'));
  await expect(root).not.toHaveAttribute('data-streaming');
  await page.locator('.workspace').evaluate(node => node.classList.remove('settings-open'));
  await expect(root).toHaveAttribute('data-streaming', '');
  await tile.evaluate(node => node.remove());
  await expect(root).not.toHaveAttribute('data-streaming');
});

test('page state: two background runs flatten glass, one only does while hidden', async ({ page }) => {
  await page.route('**/page-state-test', route => route.fulfill({ contentType: 'text/html', body: `
    <main class="workspace"><section class="main-pane"><div class="work-area">
      <div class="conversation-pane"><div id="transcript"></div></div>
    </div></section></main>` }));
  await page.goto('/page-state-test');
  await page.evaluate(async () => {
    const { watchPageState, setPageStreamCount } = await import('/src/scenes/page-state.ts');
    setPageStreamCount(1);
    watchPageState();
  });
  const publish = (count: number) => page.evaluate(async total => {
    (await import('/src/scenes/page-state.ts')).setPageStreamCount(total);
  }, count);
  const root = page.locator('html');
  await expect(root).not.toHaveAttribute('data-streaming');
  await publish(2);
  await expect(root).toHaveAttribute('data-streaming', '');
  await page.locator('.workspace').evaluate(node => node.classList.add('settings-open'));
  await expect(root).toHaveAttribute('data-streaming', '');
  await publish(1);
  await expect(root).not.toHaveAttribute('data-streaming');
  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, value: true });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect(root).toHaveAttribute('data-streaming', '');
  await publish(0);
  await expect(root).not.toHaveAttribute('data-streaming');
  // Hidden runs still count without a sidebar indicator.
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expect(root).toHaveAttribute('data-streaming', '');
  await page.evaluate(() => {
    delete (document as { hidden?: boolean }).hidden;
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect(root).not.toHaveAttribute('data-streaming');
});

test('page state: collapsing Active keeps two background runs flat until one ends', async ({ page }) => {
  await holdRun(page);
  const root = page.locator('html');
  const start = (id: string) => page.evaluate(async sessionId => {
    const { call } = await import('/src/bridge.ts');
    await call('send_message', { sessionId, text: 'Keep working in the background' });
  }, id);
  const indicators = page.locator('#navigation .task-indicator.running');
  await start('session-2');
  await expect(indicators).toHaveCount(1);
  await expect(root).not.toHaveAttribute('data-streaming');
  await start('session-3');
  await expect(indicators).toHaveCount(2);
  await expect(page.locator('#transcript')).not.toHaveAttribute('data-running');
  await expect(root).toHaveAttribute('data-streaming', '');
  const active = page.locator('[data-action="toggle-section"][data-section="active"]');
  await active.click();
  await expect(active).toHaveAttribute('aria-expanded', 'false');
  await expect(indicators).toHaveCount(0);
  await expect(root).toHaveAttribute('data-streaming', '');
  await page.evaluate(() => (window as Window & { __pageStateFinish(): void }).__pageStateFinish());
  await expect(active).toHaveAttribute('aria-expanded', 'false');
  await expect(root).not.toHaveAttribute('data-streaming');
});

test('page state: maximizing the terminal covers the running work area but not the inspector', async ({ page }) => {
  await holdRun(page);
  const root = page.locator('html');
  await expect(page.locator('#transcript')).toBeVisible();
  await page.locator('#transcript').evaluate(node => node.setAttribute('data-running', ''));
  await expect(root).toHaveAttribute('data-streaming', '');
  await page.locator('.workspace-header [data-action="terminal"]').click();
  await page.getByRole('button', { name: 'Maximize terminal', exact: true }).click();
  await expect(page.locator('#transcript')).toBeHidden();
  await expect(root).not.toHaveAttribute('data-streaming');
  await page.getByRole('button', { name: 'Restore terminal', exact: true }).click();
  await expect(root).toHaveAttribute('data-streaming', '');
  await page.locator('#transcript').evaluate(node => node.removeAttribute('data-running'));
  await page.locator('#prompt').fill('/btw Keep the inspector running');
  await page.locator('#prompt').press('Enter');
  await expect(page.locator('.btw-stream-region .live-text')).toHaveText('Streaming reply');
  await page.getByRole('button', { name: 'Maximize terminal', exact: true }).click();
  await expect(page.locator('#transcript')).toBeHidden();
  await expect(page.locator('.btw-stream-region')).toBeVisible();
  await expect(root).toHaveAttribute('data-streaming', '');
});
