import { expect, test } from '@playwright/test';
import { prompt, openApp, holdRun, held, computerUiArmed, computerUiReady } from './computer-use-helpers';

test('Steer on an unattended queued entry into a run with computer tools says Not delivered and keeps it queued', async ({ page }) => {
  // Holds the preview run so the task stays running, as tests/message-queue.spec.ts does.
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    const body = source.replace(marker, `(window.__steerCalls ??= []).push({ command, args: structuredClone(args) });
      if (command === 'send_message') { session(args.sessionId).status = 'running'; return; }
      switch (command) {`);
    await route.fulfill({ response, body });
  });
  await openApp(page);
  await prompt(page).fill('Build the feature');
  await prompt(page).press('Enter');
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
  await prompt(page).fill('From a schedule');
  await prompt(page).press('Enter');
  const queue = page.getByRole('region', { name: 'Queued messages', exact: true });
  await expect(queue.locator('.queue-text')).toHaveText(['From a schedule']);
  // Native code records the origin; here the entry is marked unattended and the run as having computer tools.
  await page.evaluate(() => {
    const entries = JSON.parse(localStorage.getItem('pandacode.preview.queue') ?? '[]');
    localStorage.setItem('pandacode.preview.queue', JSON.stringify(entries.map((e: any) => ({ ...e, unattended: true }))));
    (window as any).__previewComputerRuns = [entries[0].sessionId];
  });
  await queue.getByRole('button', { name: 'Steer now: From a schedule' }).click();
  await expect(page.locator('#toast')).toContainText('PandaCode can’t confirm this message was sent at this Mac, so it can’t go into a run that uses your apps. It will send when the run ends.');
  await expect(queue.locator('.queue-text')).toHaveText(['From a schedule']);
  const steers = await page.evaluate(() => (window as any).__steerCalls.filter((c: any) => c.command === 'steer_task' || c.command === 'queue_take_steered'));
  expect(steers.map((c: any) => [c.command, Boolean(c.args.queueEntryId)])).toEqual([['steer_task', true]]);
});

test('a failed steer native queued again says it was queued and the webview does not queue it', async ({ page }) => {
  await holdRun(page);
  await page.evaluate(() => { (window as any).__previewSteerSettle = 'requeued'; });
  await prompt(page).fill('Theirs [steer-fails]');
  await page.getByRole('button', { name: 'Steer the running turn' }).click();
  await expect(page.locator('#toast')).toContainText('The agent could not take that message, so it was queued.');
  const queue = page.getByRole('region', { name: 'Queued messages', exact: true });
  await expect(queue.locator('.queue-text')).toHaveText(['Theirs [steer-fails]']);
  expect(await held(page, 'queue_add')).toEqual([]);
});

test('a failed steer native could not queue says it was not delivered and not queued', async ({ page }) => {
  await holdRun(page);
  await page.evaluate(() => { (window as any).__previewSteerSettle = 'lost'; });
  await prompt(page).fill('Gone [steer-fails]');
  await page.getByRole('button', { name: 'Steer the running turn' }).click();
  await expect(page.locator('#toast')).toContainText('so it was not delivered and not queued.');
  await expect(page.getByRole('region', { name: 'Queued messages', exact: true })).toHaveCount(0);
  expect(await held(page, 'queue_add')).toEqual([]);
});

test('Send now on an unattended entry into a computer run keeps it queued with the user copy, no stop and no send', async ({ page }) => {
  await holdRun(page);
  // The badge shows only while computer use is on.
  await computerUiArmed(page);
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true }));
  await expect(prompt(page)).toHaveAttribute('aria-description', /running app/);
  await prompt(page).fill('From a schedule');
  await prompt(page).press('Enter');
  const queue = page.getByRole('region', { name: 'Queued messages', exact: true });
  await expect(queue.locator('.queue-text')).toHaveText(['From a schedule']);
  await page.evaluate(() => {
    const entries = JSON.parse(localStorage.getItem('pandacode.preview.queue') ?? '[]');
    localStorage.setItem('pandacode.preview.queue', JSON.stringify(entries.map((e: any) => ({ ...e, unattended: true }))));
    (window as any).__previewComputerRuns = [entries[0].sessionId];
  });
  await queue.getByRole('button', { name: 'Send now: From a schedule' }).click();
  await expect(page.locator('#toast')).toContainText('PandaCode can’t confirm this message was sent at this Mac, so it can’t go into a run that uses your apps. It will send when the run ends.');
  await expect(page.locator('#toast')).not.toContainText('queue_message');
  await expect(queue.locator('.queue-text')).toHaveText(['From a schedule']);
  // Native refused it: Steer is gone, and the row keeps one badge that says why.
  await page.evaluate(() => (window as any).__previewEmit('queue-changed', { sessionId: JSON.parse(localStorage.getItem('pandacode.preview.queue') ?? '[]')[0].sessionId }));
  const row = queue.locator('.queue-row').first();
  await expect(row.getByRole('button', { name: 'Steer now: From a schedule' })).toHaveCount(0);
  await expect(row.locator('.queue-badge')).toHaveText(['Not started here']);
  await expect(row).toHaveAccessibleName('Queued message 1, not started here: From a schedule');
  expect((await held(page, 'steer_task')).length).toBe(1);
  expect(await held(page, 'stop_task')).toEqual([]);
  expect(await held(page, 'stop_session')).toEqual([]);
  expect((await held(page, 'send_message')).length).toBe(1);
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
});

test('the mock gives a follow-up its run origin and fails closed without one', async ({ page }) => {
  await openApp(page);
  const origins = await page.evaluate(async () => {
    const { call } = await import('/src/bridge.ts' as string);
    const sessionId = 'session-unknown-origin';
    const tasks = await call('list_sessions', {}).catch(() => []);
    const id = (Array.isArray(tasks) && tasks[0]?.id) || sessionId;
    const add = async (flags: Record<string, boolean>) => (await call('queue_add', { sessionId: id, text: 'x', attachments: [], ...flags })).unattended;
    return [await add({ followUp: true }), await add({ followUp: false }), await add({}), await add({ attended: true })];
  });
  // No run recorded for the task in this window: a follow-up and a send without `attended: true` are unattended;
  // only the composer's own (`attended: true`) is attended.
  expect(origins).toEqual([true, true, true, false]);
});

test('an unattended queued entry is marked Not started here, with why', async ({ page }) => {
  await holdRun(page);
  await prompt(page).fill('From a schedule');
  await prompt(page).press('Enter');
  await prompt(page).fill('Mine');
  await prompt(page).press('Enter');
  const queue = page.getByRole('region', { name: 'Queued messages', exact: true });
  await expect(queue.locator('.queue-text')).toHaveText(['From a schedule', 'Mine']);
  // Native marks the origin, then queue-changed makes the composer read the queue again.
  const mark = () => page.evaluate(() => {
    const entries = JSON.parse(localStorage.getItem('pandacode.preview.queue') ?? '[]');
    localStorage.setItem('pandacode.preview.queue', JSON.stringify(entries.map((e: any) => ({ ...e, unattended: e.text === 'From a schedule' }))));
    (window as any).__previewEmit('queue-changed', { sessionId: entries[0].sessionId });
  });
  await mark();
  const rows = queue.locator('.queue-row');
  // Computer use off (the preview default): the mark means nothing to the user, so no badge.
  await expect(rows.nth(0)).toHaveAccessibleName('Queued message 1: From a schedule');
  await expect(queue.getByText('Not started here')).toHaveCount(0);
  await computerUiArmed(page);
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true }));
  await expect(prompt(page)).toHaveAttribute('aria-description', /running app/);
  await mark();
  const badge = rows.nth(0).getByText('Not started here', { exact: true });
  await expect(badge).toBeVisible();
  await expect(badge).toHaveAccessibleDescription('Not started at this Mac, so it won’t get computer tools.');
  await expect(rows.nth(1).getByText('Not started here')).toHaveCount(0);
  await expect(rows.nth(0)).toHaveAccessibleName('Queued message 1, not started here: From a schedule');
  await expect(rows.nth(1)).toHaveAccessibleName('Queued message 2: Mine');
  await expect(rows.nth(0).getByRole('button', { name: 'Steer now: From a schedule' })).toHaveAttribute('title', 'Steer message (refused while the agent is using your apps: it was not started at this Mac)');
});

test('a user-typed steer that fails is queued again attended, even in a run an unattended entry started', async ({ page }) => {
  // Holds the run like holdRun, and records each launch's origin as message_queue::send_origin does.
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    const body = source.replace(marker, `if (command === 'send_message') { previewRunOrigins.set(String(args.sessionId), previewTakenUnattended.has(String(args.queueEntryId ?? ''))); session(args.sessionId).status = 'running'; return; }
      switch (command) {`);
    await route.fulfill({ response, body });
  });
  await openApp(page);
  await prompt(page).fill('Build the feature');
  await prompt(page).press('Enter');
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
  const sessionId = await prompt(page).getAttribute('data-session-id');
  // Deliver an unattended entry: the preview records this run as unattended.
  const origin = await page.evaluate(async sessionId => {
    const { call } = await import('/src/bridge.ts' as string);
    const entry = await call('queue_add', { sessionId, text: 'From a bot', attachments: [] });
    // Native marks a bot's entry unattended; here it is marked in the preview's store.
    const stored = JSON.parse(localStorage.getItem('pandacode.preview.queue') ?? '[]');
    localStorage.setItem('pandacode.preview.queue', JSON.stringify(stored.map((e: any) => e.id === entry.id ? { ...e, unattended: true } : e)));
    await call('queue_take', { id: entry.id });
    await call('send_message', { sessionId, text: 'From a bot', queueEntryId: entry.id });
    // The run's own automatic follow-up now takes its unattended origin; remove it so only the steer is left.
    const followUp = await call('queue_add', { sessionId, text: 'Automatic', attachments: [], followUp: true });
    await call('queue_remove', { id: followUp.id });
    return followUp.unattended;
  }, sessionId);
  expect(origin).toBe(true);
  await prompt(page).fill('Mine [steer-fails]');
  await page.getByRole('button', { name: 'Steer the running turn' }).click();
  await expect(page.locator('#toast')).toContainText('The agent could not take that message, so it was queued.');
  const queued = await page.evaluate(async sessionId => {
    const { call } = await import('/src/bridge.ts' as string);
    return (await call('queue_list', { sessionId })).filter((e: { text: string }) => e.text === 'Mine [steer-fails]');
  }, sessionId);
  expect(queued.map((e: { unattended: boolean }) => e.unattended)).toEqual([false]);
});

test('computer_act rows name hold, mouse_down, mouse_up, a path drag and back/forward clicks', async ({ page }) => {
  await openApp(page);
  // The rows register when computer use's lazy UI loads: here once computer use is turned on.
  await computerUiArmed(page);
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true }));
  await computerUiReady(page);
  const rows = await page.evaluate(async () => {
    const { pandacodeTrace } = await import('/src/tool-trace-pandacode.ts' as string);
    const act = (step: Record<string, unknown>) => { const t = pandacodeTrace('computer_act', { app: 'Figma', actions: [step] }, '', false); return `${t.verb} ${t.object}`.trim(); };
    return [
      act({ type: 'hold', key: 'shift', ms: 400 }),
      act({ type: 'mouse_down', ref: 'e3' }),
      act({ type: 'mouse_up', x: 10, y: 20 }),
      act({ type: 'drag', path: [[1, 2], [3, 4], [5, 6]] }),
      act({ type: 'click', x: 10, y: 20, button: 'back' }),
      act({ type: 'click', ref: 'e5', button: 'forward' }),
    ];
  });
  expect(rows).toEqual([
    'Held shift for 400 ms in Figma',
    'Pressed the mouse at element e3 in Figma',
    'Released the mouse at (10, 20) in Figma',
    'Dragged 3 points in Figma',
    'Clicked Back at (10, 20) in Figma',
    'Clicked Forward at element e5 in Figma',
  ]);
});

test('a failed call macOS refused with Operation not permitted hints at Isolate agents, once', async ({ page }) => {
  await openApp(page);
  // The hint shows only while native reports isolation active (macOS, setting on).
  await page.evaluate(() => (window as any).__previewComputerStatus({ isolateAgents: true }));
  await expect.poll(() => page.evaluate(async () => (await import('/src/tool-trace-errors.ts' as string)).isolationHintHtml('ls: /Users/you/Documents: Operation not permitted'))).not.toBe('');
  const html = await page.evaluate(async () => {
    const { toolPreview } = await import('/src/tool-trace-cards.ts' as string);
    const shell = (output: string) => toolPreview({ name: 'Bash', status: 'failed', input: JSON.stringify({ command: 'ls ~/Documents' }), output });
    return {
      refused: shell('ls: /Users/you/Documents: Operation not permitted\nExit code 1'),
      other: shell('ls: /Users/you/nope: No such file or directory\nExit code 1'),
      // An EPERM outside the protected folders (SIP, TCC elsewhere) is not about isolation.
      system: shell('rm: /usr/bin/x: Operation not permitted\nExit code 1'),
      edit: toolPreview({ name: 'Edit', status: 'failed', input: JSON.stringify({ file_path: '/Users/you/Documents/a.txt', old_string: 'a', new_string: 'b' }), output: 'EPERM: Operation not permitted, open \'/Users/you/Documents/a.txt\'' }),
    };
  });
  const HINT = 'Isolate agents is on, so macOS blocks agents from ~/Documents, ~/Desktop and ~/Downloads. Move the project out of them, or turn it off in Settings → Computer use → Isolate agents.';
  const count = (text: string) => text.split(HINT).length - 1;
  expect(count(html.refused)).toBe(1);
  expect(count(html.edit)).toBe(1);
  expect(count(html.other)).toBe(0);
  expect(count(html.system)).toBe(0);
  // The hint renders in the card as a note.
  await page.setContent(html.refused);
  await expect(page.locator('.tool-trace-card .tool-trace-isolation-hint')).toHaveText(HINT);
});

test('with computer use on, an Operation not permitted failure on a protected folder says work from schedules and bots is isolated', async ({ page }) => {
  await openApp(page);
  // Isolate agents off, computer use on: native reports forcedIsolation only.
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true, isolateAgents: false }));
  const hint = () => page.evaluate(async () => (await import('/src/tool-trace-errors.ts' as string)).isolationHintHtml('ls: /Users/you/Documents: Operation not permitted'));
  await expect.poll(hint).toContain('If this run came from a schedule, bot, Connect, web tab, agent or board Start, computer use runs it isolated, and macOS blocks it from ~/Documents, ~/Desktop and ~/Downloads. Move the project out of them.');
  expect(await page.evaluate(async () => (await import('/src/tool-trace-errors.ts' as string)).isolationHintHtml('No such file or directory'))).toBe('');
  // A run whose project lives in a protected folder often names no path: its working directory is unreadable.
  const forced = (out: string) => page.evaluate(async o => (await import('/src/tool-trace-errors.ts' as string)).isolationHintHtml(o), out);
  for (const out of ['shell-init: error retrieving current directory: getcwd: cannot access parent directories: Operation not permitted',
    'fatal: Unable to read current working directory: Operation not permitted', 'cat: $HOME/Desktop/a: Operation not permitted',
    "open '/Users/you/Downloads': Operation not permitted"]) expect(await forced(out), out).toContain('tool-trace-isolation-hint');
  // A folder name must end its path segment; a protected path without EPERM stays quiet.
  for (const out of ['/Users/you/Documents-old/a: Operation not permitted', '/Users/you/DocumentsX: Operation not permitted', 'getcwd: No such file or directory'])
    expect(await forced(out), out).toBe('');
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: false }));
  await expect.poll(hint).toBe('');
});

test('with computer use on, the forced hint shows only on a failed card that names a protected folder', async ({ page }) => {
  await openApp(page);
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true, isolateAgents: false }));
  const card = (output: string) => page.evaluate(async out => (await import('/src/tool-trace-cards.ts' as string)).toolPreview({ name: 'Bash', status: 'failed', input: JSON.stringify({ command: 'x' }), output: out }), output);
  await expect.poll(() => card('~/Documents/a.txt: Operation not permitted')).toContain('tool-trace-isolation-hint');
  const system = await card('/usr/bin/x: Operation not permitted');
  const documents = await card('~/Documents/a.txt: Operation not permitted');
  // Rendered and expanded: a SIP/TCC refusal outside the protected folders gets no hint.
  await page.setContent(`<details open>${system}</details>`);
  await expect(page.locator('.tool-trace-card')).toHaveCount(1);
  await expect(page.locator('.tool-trace-isolation-hint')).toHaveCount(0);
  await page.setContent(`<details open>${documents}</details>`);
  await expect(page.locator('.tool-trace-isolation-hint')).toHaveText('If this run came from a schedule, bot, Connect, web tab, agent or board Start, computer use runs it isolated, and macOS blocks it from ~/Documents, ~/Desktop and ~/Downloads. Move the project out of them.');
});

test('with computer use on, a bare Operation not permitted gets the forced hint only when the run’s project is in a protected folder', async ({ page }) => {
  await openApp(page);
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true, isolateAgents: false }));
  const card = (path: string) => page.evaluate(async ([out, p]) => (await import('/src/tool-trace-cards.ts' as string)).toolPreview({ name: 'Bash', status: 'failed', input: JSON.stringify({ command: 'ls' }), output: out }, p), ['ls: .: Operation not permitted', path]);
  await expect.poll(() => card('/Users/you/Documents/app')).toContain('tool-trace-isolation-hint');
  expect(await card('/tmp/app')).not.toContain('tool-trace-isolation-hint');
  // A folder name must end its path segment.
  expect(await card('/Users/you/Documents-old/app')).not.toContain('tool-trace-isolation-hint');  // A known path outside them only adds cases: a worker's row from another worktree that can't read its cwd still gets it.
  const cwd = await page.evaluate(async p => (await import('/src/tool-trace-cards.ts' as string)).toolPreview({ name: 'Bash', status: 'failed', input: JSON.stringify({ command: 'ls' }), output: 'shell-init: error retrieving current directory: getcwd: cannot access parent directories: Operation not permitted' }, p), '/tmp/app');
  expect(cwd).toContain('tool-trace-isolation-hint');
});

test('a transcript row with a bare Operation not permitted gets the forced hint when the thread’s project is in ~/Documents', async ({ page }) => {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    await route.fulfill({ response, body: `${source}
projects[0].path = '/Users/you/Documents/orbit';
messages['session-1'].push({ id: 99002, sessionId: 'session-1', role: 'tool', createdAt: Date.now(), content: encodeTool({ id: 'eperm-ls', name: 'Bash', status: 'failed', input: JSON.stringify({ command: 'ls' }), output: 'ls: .: Operation not permitted' }) });
` });
  });
  await openApp(page);
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true, isolateAgents: false }));
  // Computer use's trace rules load lazily: wait for them before the row's body is drawn.
  await expect.poll(() => page.evaluate(async () => (await import('/src/tool-trace-errors.ts' as string)).isolationHintHtml('ls: /Users/you/Documents: Operation not permitted'))).not.toBe('');
  // The failed command closes the turn in its own group: open it, then the row (its body is drawn on open).
  await page.getByText(/^Couldn.t run 1 command$/).first().click();
  const card = page.locator('details[data-tool-name="Bash"][data-tool-status="failed"]');
  await expect(card).toHaveCount(1);
  if (!await card.evaluate(el => (el as HTMLDetailsElement).open)) await card.locator('> summary').click();
  await expect(card.locator('.tool-trace-isolation-hint')).toHaveText('If this run came from a schedule, bot, Connect, web tab, agent or board Start, computer use runs it isolated, and macOS blocks it from ~/Documents, ~/Desktop and ~/Downloads. Move the project out of them.');
});

test('a computer row drawn before the lazy computer UI loads is drawn again as a computer row', async ({ page }) => {
  // A saved computer call on the opened thread, drawn on first paint.
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    await route.fulfill({ response, body: `${source}
messages['session-1'].push({ id: 99001, sessionId: 'session-1', role: 'tool', createdAt: Date.now(), content: encodeTool({ id: 'held-act', name: 'pandacode_computer_act', status: 'completed', input: JSON.stringify({ app: 'Figma', actions: [{ type: 'click', ref: 'e5' }] }), output: '{"ok":true}' }) });
` });
  });
  // Hold the computer rows' lazy chunk (computer use is off, so only the drawn row asks for it): until it registers,
  // the row reads as a generic PandaCode tool.
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  await page.route('**/src/tool-trace-computer.ts*', async route => { await held; await route.continue(); });
  await openApp(page);
  const card = page.locator('[data-tool-name="pandacode_computer_act"]'), row = card.locator('> summary');
  await expect(card).toHaveCount(1);
  await expect(card).toHaveAttribute('data-tool-family', 'pandacode');
  await expect(row.locator('.tool-trace-verb')).toHaveText('Used');
  release();
  await expect(card).toHaveAttribute('data-tool-family', 'computer');
  await expect(row.locator('.tool-trace-verb')).toHaveText('Clicked');
  await expect(row.locator('.tool-trace-object')).toHaveText('element e5 in Figma');
});

test('a failed steer this window did not send is queued again unattended', async ({ page }) => {
  // A reload or another window sent it: this window has no record of it, so its origin is unknown and fails closed.
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    const body = source.replace(marker, `(window.__steerCalls ??= []).push({ command, args: structuredClone(args) });
      if (command === 'send_message') { session(args.sessionId).status = 'running'; return; }
      switch (command) {`);
    await route.fulfill({ response, body: `${body}\nwindow.__steerAgent = agent;\n` });
  });
  await openApp(page);
  await prompt(page).fill('Build the feature');
  await prompt(page).press('Enter');
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
  await page.evaluate(() => (window as any).__steerAgent({ sessionId: 'session-1', kind: 'steer', text: 'Sent before a reload', data: { id: 'steer-elsewhere', status: 'failed', mode: 'live' } }));
  const queue = page.getByRole('region', { name: 'Queued messages', exact: true });
  await expect(queue.locator('.queue-text')).toHaveText(['Sent before a reload']);
  const adds = await page.evaluate(() => (window as any).__steerCalls.filter((c: any) => c.command === 'queue_add').map((c: any) => c.args));
  expect(adds).toEqual([{ sessionId: 'session-1', text: 'Sent before a reload', attachments: [] }]);
});
