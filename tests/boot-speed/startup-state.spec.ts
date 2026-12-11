import { expect, test, type Page } from '@playwright/test';
import { previewBody, type BootWindow, type CallWindow, type BootstrapWindow, recordCalls } from './helpers';

const SPLIT_READS = ['list_projects', 'list_sessions', 'queue_list', 'get_messages', 'get_task', 'architect_get'];
const callsBeforePaint = async (page: Page) => {
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 10_000 });
  const calls = await page.evaluate(() => (window as CallWindow).__appCalls ?? []);
  return calls.slice(0, calls.indexOf('|painted|'));
};

test('boot paints the last thread from one bootstrap_state request', async ({ page }) => {
  await recordCalls(page, 'session-1');
  await page.goto('/');
  const before = await callsBeforePaint(page);
  expect(before.filter(command => command === 'bootstrap_state')).toHaveLength(1);
  expect(before.filter(command => SPLIT_READS.includes(command) || command === 'open_thread'), 'no other read for the first thread').toEqual([]);
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
  await expect(page.locator('#prompt')).toBeFocused();
});

test('boot restores a mirror and immediately reads the host team', async ({ page }) => {
  await recordCalls(page, 'mirror-team');
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    await route.fulfill({ response, body: source + '\nwindow.__previewMirrorTeam();\n' });
  });
  await page.goto('/');
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'mirror-team');
  await expect.poll(() => page.evaluate(() => (window as CallWindow).__appCalls)).toContain('remote_team');
  await expect(page.locator('#agents-toggle')).toBeVisible();
});

async function holdBootstrap(page: Page): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = 'result = { projects: projectList, sessions: sessionList, queues,';
    expect(source).toContain(marker);
    const body = source.replace(marker, 'await new Promise(resolve => { window.__releaseBootstrap = resolve; }); ' + marker);
    await route.fulfill({ response, body: previewBody(body) + '\nwindow.__removeBootTeam = () => { architect.remove(["session-1"]); emit("architect-event", { sessionId: "session-1", removed: true }); };\n' });
  });
  await page.addInitScript(() => { localStorage.setItem('pandacode.openThread', 'session-1'); });
  await page.goto('/');
  await page.waitForFunction(() => typeof (window as BootstrapWindow).__releaseBootstrap === 'function');
}

test('boot keeps a team removal announced while the startup snapshot is held', async ({ page }) => {
  await recordCalls(page, 'session-1');
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.preview.architect-configs', JSON.stringify({
      'session-1': { auto: true, workspace: 'shared', workers: [], maxParallel: 2 },
    }));
  });
  await holdBootstrap(page);
  await page.evaluate(() => {
    const w = window as BootstrapWindow;
    w.__removeBootTeam();
    w.__releaseBootstrap!();
  });
  const field = page.locator('#prompt');
  await expect(field).toHaveAttribute('data-session-id', 'session-1');
  await expect(field).toBeEnabled();
  await field.fill('Send after the team was removed.');
  await page.locator('#composer button[type="submit"].send-button').click();
  const sendRoutes = () => page.evaluate(() => (window as CallWindow).__appCalls?.filter(command => command === 'send_message' || command === 'architect_start'));
  await expect.poll(sendRoutes).toEqual(['send_message']);
});

test('boot subscribes before the startup read and sees a team removed immediately after capture', async ({ page }) => {
  await recordCalls(page, 'session-1', true);
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.preview.architect-configs', JSON.stringify({
      'session-1': { auto: true, workspace: 'shared', workers: [], maxParallel: 2 },
    }));
  });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const start = /case ["']bootstrap_state["']\s*:\s*\{/;
    const capture = /result = \{ projects: projectList, sessions: sessionList, queues, [^\n]+\};/;
    expect(source).toMatch(start);
    expect(source).toMatch(capture);
    await route.fulfill({ response, body: source
      .replace(start, '$& window.__bootListeners = [...listeners.keys()];')
      .replace(capture, `$&
        architect.remove(['session-1']);
        emit('architect-event', { sessionId: 'session-1', removed: true });`) });
  });
  await page.goto('/');
  const field = page.locator('#prompt');
  await expect(field).toHaveAttribute('data-session-id', 'session-1');
  await expect(field).toBeEnabled();
  const listeners = await page.evaluate(() => (window as Window & { __bootListeners: string[] }).__bootListeners);
  expect(listeners).toEqual(expect.arrayContaining(['architect-event', 'sessions-changed', 'queue-changed']));
  await field.fill('Send after the team was removed.');
  await field.press('Enter');
  await expect.poll(() => page.evaluate(() => (window as CallWindow).__appCalls?.filter(command => command === 'send_message' || command === 'architect_start'))).toEqual(['send_message']);
});

test('boot keeps a task announced while the startup snapshot is held', async ({ page }) => {
  await holdBootstrap(page);
  const id = await page.evaluate(async () => {
    const preview = await import((window as BootstrapWindow).__pandacodePreviewUrl);
    const task = await preview.invoke('create_session', { projectId: 'project-1', provider: 'claude', draft: false });
    (window as BootWindow).__bootEmit!('sessions-changed', {});
    return task.id as string;
  });
  const row = page.locator(`#navigation .task-item[data-id="${id}"]`);
  await expect(row).toBeVisible();
  await page.evaluate(() => (window as BootstrapWindow).__releaseBootstrap!());
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await expect(row).toBeVisible();
});

test('boot keeps a rename announced while the startup snapshot is held', async ({ page }) => {
  await holdBootstrap(page);
  const title = 'Renamed while booting';
  await page.evaluate(async title => {
    const w = window as BootstrapWindow;
    const preview = await import(w.__pandacodePreviewUrl);
    await preview.invoke('update_session', { sessionId: 'session-1', title });
    w.__bootEmit!('sessions-changed', {});
  }, title);
  const row = page.locator('#navigation .task-item[data-id="session-1"] .task-title');
  await expect(row).toHaveText(title);
  await page.evaluate(() => (window as BootstrapWindow).__releaseBootstrap!());
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
  await expect(page.getByRole('button', { name: 'Send message', exact: true })).toBeEnabled();
  await page.keyboard.press('ControlOrMeta+k');
  await page.locator('#command-query').fill(title);
  await expect(page.locator('#command-results button[data-id="session-1"]')).toContainText(title);
  await expect(row).toHaveText(title);
});

test('with no remembered thread, boot opens the newest with one open_thread and no split reads', async ({ page }) => {
  await recordCalls(page);
  await page.goto('/');
  const before = await callsBeforePaint(page);
  expect(before.filter(command => command === 'bootstrap_state')).toHaveLength(1);
  expect(before.filter(command => command === 'open_thread')).toHaveLength(1);
  expect(before.filter(command => SPLIT_READS.includes(command))).toEqual([]);
});

test('a thread switch is one open_thread request and draws crisply, with no cross-fade', async ({ page }) => {
  await recordCalls(page, 'session-1');
  await page.goto('/');
  await callsBeforePaint(page);
  await expect(page.locator('#prompt')).toBeEnabled();
  await page.evaluate(() => { (window as CallWindow).__appCalls = []; });
  const target = page.locator('#navigation .task-item[data-id="session-2"]');
  // Sampled on the frames after the click: the transcript is never translucent and never animates its opacity.
  const frames = await target.evaluate(row => new Promise<{ opacity: number; fading: boolean }[]>(resolve => {
    const transcript = document.querySelector<HTMLElement>('#transcript')!, seen: { opacity: number; fading: boolean }[] = [];
    (row as HTMLElement).click();
    const sample = () => {
      seen.push({ opacity: Number(getComputedStyle(transcript).opacity), fading: transcript.getAnimations().some(animation => animation.playState === 'running') });
      if (seen.length < 12) requestAnimationFrame(sample); else resolve(seen);
    };
    requestAnimationFrame(sample);
  }));
  expect(frames.filter(frame => frame.opacity < 1 || frame.fading), 'translucent or fading frames').toEqual([]);
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-2');
  await expect(target).toHaveClass(/selected/);
  await expect(page.locator('#navigation .task-item.selected')).toHaveCount(1);
  await expect.poll(() => page.evaluate(() => (window as CallWindow).__appCalls ?? [])).toContain('open_thread');
  const calls = await page.evaluate(() => (window as CallWindow).__appCalls ?? []);
  expect(calls.filter(command => command === 'open_thread')).toHaveLength(1);
  expect(calls.filter(command => ['get_messages', 'get_task', 'architect_get'].includes(command))).toEqual([]);
});

test('opening a thread from the command palette clears the dialog and its motion surfaces on Enter', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
  const title = await page.locator('#navigation .task-item[data-id="session-2"] .task-title').innerText();
  await page.keyboard.press('ControlOrMeta+k');
  const query = page.locator('#command-query');
  await query.fill(title);
  await expect(page.locator('#command-results .command-selected')).toHaveAttribute('data-id', 'session-2');
  const remaining = await query.evaluate(field => {
    field.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true }));
    return Array.from(document.querySelectorAll('#dialog[open], .dialog-ghost-stage:not([hidden]), .dialog-plate:not([hidden]), .dialog-scrim:not([hidden])'), node => node.className);
  });
  expect(remaining).toEqual([]);
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-2');
});

/* Boot asks only for what the first thread draws (bootstrap_state); the harness list, bots, wake-ups, machine
 * orchestration and connections are asked once it has painted. */
const AFTER_PAINT = ['list_providers', 'bots_list', 'bot_shared_channels', 'schedules_list', 'orchestration_status', 'connections_list'];

test('boot asks for the harness list, bots, wake-ups and orchestration only after the first thread has painted', async ({ page }) => {
  await recordCalls(page, 'session-1');
  await page.goto('/');
  const before = await callsBeforePaint(page);
  expect(before.filter(command => AFTER_PAINT.includes(command)), 'nothing deferred goes ahead of the first paint').toEqual([]);
  // They still come, once the thread is on screen.
  for (const command of AFTER_PAINT) await expect.poll(() => page.evaluate(() => (window as CallWindow).__appCalls ?? []), { timeout: 10_000, message: command }).toContain(command);
  await expect(page.locator('#prompt')).toBeFocused();
});

test('boot does not leave a phantom restart hold when a live queue-changed empties the queue during boot', async ({ page }) => {
  type QueueBoot = Window & {
    __releaseBootstrap?: () => void;
    __removedQueueRead?: boolean;
    __queueHolds?: { sessionId: string; held: boolean }[];
    __removeDuringBoot: () => Promise<void>;
    __queueAfterBoot: () => Promise<void>;
  };
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.openThread', 'session-1');
    localStorage.setItem('pandacode.preview.queue', JSON.stringify([
      { id: 'removed', sessionId: 'session-1', position: 0, text: 'Removed while booting', attachments: [], createdAt: 1, updatedAt: 1 },
    ]));
  });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const snapshot = 'result = { projects: projectList, sessions: sessionList, queues,';
    const queueRead = /case ["']queue_list["']\s*:/;
    const queueHold = /case ["']set_queue_hold["']\s*:/;
    expect(source).toContain(snapshot);
    expect(source).toMatch(queueRead);
    expect(source).toMatch(queueHold);
    const body = source
      .replace(snapshot, 'await new Promise(resolve => { window.__releaseBootstrap = resolve; }); ' + snapshot)
      .replace(queueRead, '$& if (args.sessionId === "session-1") window.__removedQueueRead = true;')
      .replace(queueHold, '$& (window.__queueHolds ??= []).push({ sessionId: args.sessionId, held: Boolean(args.held) });')
      + '\nwindow.__removeDuringBoot = async () => { await invoke("queue_remove", { id: "removed" }); emit("queue-changed", { sessionId: "session-1" }); };'
      + '\nwindow.__queueAfterBoot = async () => { await invoke("queue_add", { sessionId: "session-1", text: "Queued after boot", attachments: [] }); emit("queue-changed", { sessionId: "session-1" }); };\n';
    await route.fulfill({ response, body });
  });
  await page.goto('/');
  await page.waitForFunction(() => typeof (window as QueueBoot).__releaseBootstrap === 'function');
  await page.evaluate(() => (window as QueueBoot).__removeDuringBoot());
  await page.waitForFunction(() => (window as QueueBoot).__removedQueueRead);
  await page.evaluate(() => new Promise(requestAnimationFrame));
  await page.evaluate(() => (window as QueueBoot).__releaseBootstrap!());
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
  await expect(page.locator('#composer .queue-panel')).toHaveCount(0);
  const holds = await page.evaluate(() => (window as QueueBoot).__queueHolds ?? []);
  expect(holds.filter(item => item.sessionId === 'session-1' && item.held)).toEqual([]);
  // A fresh queued message dispatches immediately instead of sitting behind a phantom restart hold.
  await page.evaluate(() => (window as QueueBoot).__queueAfterBoot());
  await expect(page.locator('#transcript')).toContainText('Queued after boot');
  await expect(page.locator('#composer .queue-resume')).toHaveCount(0);
});

test('failed boot clears deferral sets so queued messages still dispatch', async ({ page }) => {
  type FailedBootWindow = Window & {
    __failBootProjects?: () => void;
    __bootEmit?: (name: string, payload: unknown) => void;
    __queueListCount?: number;
    __queueTakes?: string[];
    __sent?: { sessionId: string; text: string }[];
    __triggerBootQueue?: (sessionId: string, text: string) => Promise<void>;
  };
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const bootstrapMarker = /case ["']bootstrap_state["']\s*:\s*\{/;
    const projectsMarker = /case ["']list_projects["']\s*:/;
    const queueListMarker = /case ["']queue_list["']\s*:/;
    const queueTakeMarker = /case ["']queue_take["']\s*:/;
    const sendMarker = /case ["']send_message["']\s*:\s*\{/;
    expect(source).toMatch(bootstrapMarker);
    expect(source).toMatch(projectsMarker);
    expect(source).toMatch(queueListMarker);
    expect(source).toMatch(queueTakeMarker);
    expect(source).toMatch(sendMarker);
    const body = source
      .replace(bootstrapMarker, `$& if (!window.__failedBootstrapOnce) { window.__failedBootstrapOnce = true; throw new Error('Controlled bootstrap failure'); }`)
      .replace(projectsMarker, `$& if (!window.__failedProjectsOnce) { window.__failedProjectsOnce = true; await new Promise(resolve => { window.__failBootProjects = resolve; }); throw new Error('Controlled projects failure'); }`)
      .replace(queueListMarker, `$& if (args.sessionId) window.__queueListCount = (window.__queueListCount ?? 0) + 1;`)
      .replace(queueTakeMarker, `$& (window.__queueTakes ??= []).push(args.id);`)
      .replace(sendMarker, `$& (window.__sent ??= []).push({ sessionId: args.sessionId, text: args.text });`)
      + `\nwindow.__triggerBootQueue = async (sessionId, text) => { await invoke('queue_add', { sessionId, text, attachments: [] }); emit('queue-changed', { sessionId }); };\n`;
    await route.fulfill({ response, body: previewBody(body) });
  });

  await page.goto('/');
  await page.waitForFunction(() => typeof (window as FailedBootWindow).__failBootProjects === 'function');
  // Populate state.sessions while boot() is still blocked on list_projects.
  await page.evaluate(() => (window as FailedBootWindow).__bootEmit!('sessions-changed', {}));
  await expect(page.locator('#navigation .task-item[data-id="session-1"]')).toBeVisible();
  // Queue a message during boot; it should be deferred until boot settles.
  await page.evaluate(() => (window as FailedBootWindow).__triggerBootQueue!('session-1', 'Queued while boot fails'));
  await expect.poll(() => page.evaluate(() => (window as FailedBootWindow).__queueListCount ?? 0)).toBeGreaterThanOrEqual(1);
  expect(await page.evaluate(() => (window as FailedBootWindow).__queueTakes ?? [])).toEqual([]);
  expect(await page.evaluate(() => (window as FailedBootWindow).__sent ?? [])).toEqual([]);

  // Now fail boot(): finishBootDeferrals() in boot().finally() must flush the deferred dispatch.
  await page.evaluate(() => (window as FailedBootWindow).__failBootProjects!());
  await expect.poll(() => page.evaluate(() => (window as FailedBootWindow).__sent ?? []), { timeout: 10_000 })
    .toEqual([{ sessionId: 'session-1', text: 'Queued while boot fails' }]);

  // Subsequent queued messages after a failed boot must also dispatch immediately, never staying wedged.
  await page.evaluate(() => (window as FailedBootWindow).__triggerBootQueue!('session-2', 'Queued after boot failure'));
  await expect.poll(() => page.evaluate(() => (window as FailedBootWindow).__sent ?? []), { timeout: 10_000 })
    .toEqual([
      { sessionId: 'session-1', text: 'Queued while boot fails' },
      { sessionId: 'session-2', text: 'Queued after boot failure' },
    ]);
});
