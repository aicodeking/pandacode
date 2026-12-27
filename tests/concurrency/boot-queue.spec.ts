import { expect, test, type Page } from '@playwright/test';
import type { TeamSnapshot } from '../../src/architect-types';
import { prompt, live, transcript, checkRuntimeErrors, selectTask, settlePaint } from '../helpers/concurrency';

checkRuntimeErrors();


test('concurrency boot skips stale queue rows after a newer per-thread read', async ({ page }) => {
  type QueueBoot = Window & { __releaseBootstrap?: () => void; __removedQueueRead?: boolean; __removeDuringBoot: () => Promise<void> };
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.openThread', 'session-1');
    localStorage.setItem('pandacode.preview.queue', JSON.stringify([
      { id: 'removed', sessionId: 'session-1', position: 0, text: 'Removed while booting', attachments: [], createdAt: 1, updatedAt: 1 },
      { id: 'saved', sessionId: 'session-2', position: 0, text: 'Kept across restart', attachments: [], createdAt: 1, updatedAt: 1 },
    ]));
  });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const snapshot = 'result = { projects: projectList, sessions: sessionList, queues,';
    const queueRead = /case ["']queue_list["']\s*:/;
    expect(source).toContain(snapshot);
    expect(source).toMatch(queueRead);
    const body = source
      .replace(snapshot, 'await new Promise(resolve => { window.__releaseBootstrap = resolve; }); ' + snapshot)
      .replace(queueRead, '$& if (args.sessionId === "session-1") window.__removedQueueRead = true;')
      + '\nwindow.__removeDuringBoot = async () => { await invoke("queue_remove", { id: "removed" }); emit("queue-changed", { sessionId: "session-1" }); };\n';
    await route.fulfill({ response, body });
  });
  await page.goto('/');
  await page.waitForFunction(() => typeof (window as QueueBoot).__releaseBootstrap === 'function');
  await page.evaluate(() => (window as QueueBoot).__removeDuringBoot());
  await page.waitForFunction(() => (window as QueueBoot).__removedQueueRead);
  await page.evaluate(() => (window as QueueBoot).__releaseBootstrap!());
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await expect(prompt(page)).toHaveAttribute('data-session-id', 'session-1');
  await expect(page.locator('#composer .queue-panel')).toHaveCount(0);
  await selectTask(page, 2, 'conversation');
  await expect(page.locator('#composer .queue-text')).toHaveText('Kept across restart');
  await expect(page.locator('#composer .queue-resume')).toBeVisible();
});

test('concurrency keeps a saved queue held until Resume after an early queue update', async ({ page }) => {
  type QueueBoot = Window & { __releaseBootstrap: () => void; __queueRead?: boolean; __queueTakes?: string[]; __updateBootQueue: () => Promise<void> };
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.openThread', 'session-1');
    localStorage.setItem('pandacode.preview.queue', JSON.stringify([
      { id: 'saved', sessionId: 'session-1', position: 0, text: 'Saved before restart', attachments: [], createdAt: 1, updatedAt: 1 },
    ]));
  });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const snapshot = 'result = { projects: projectList, sessions: sessionList, queues,';
    expect(source).toContain(snapshot);
    const body = source
      .replace(snapshot, 'await new Promise(resolve => { window.__releaseBootstrap = resolve; }); ' + snapshot)
      .replace(/case ["']queue_list["']\s*:/, '$& if (args.sessionId === "session-1") window.__queueRead = true;')
      .replace(/case ["']queue_take["']\s*:/, '$& (window.__queueTakes ??= []).push(args.id + (args.resume ? " resumed" : ""));')
      + '\nwindow.__updateBootQueue = async () => { await invoke("queue_update", { id: "saved", text: "Edited while booting" }); emit("queue-changed", { sessionId: "session-1" }); };\n';
    await route.fulfill({ response, body });
  });
  const takes = () => page.evaluate(() => (window as QueueBoot).__queueTakes ?? []);
  await page.goto('/');
  await page.waitForFunction(() => typeof (window as QueueBoot).__releaseBootstrap === 'function');
  // Populate the live task list so dispatch could claim the entry even while the snapshot is blocked.
  await page.evaluate(() => (window as any).__previewEmit('sessions-changed', {}));
  await expect(page.locator('#navigation .task-item[data-id="session-1"]')).toBeVisible();
  await page.evaluate(() => (window as QueueBoot).__updateBootQueue());
  await page.waitForFunction(() => (window as QueueBoot).__queueRead);
  await settlePaint(page);
  expect(await takes()).toEqual([]);
  await page.evaluate(() => (window as QueueBoot).__releaseBootstrap());
  const composer = page.locator('#composer');
  await expect(composer.locator('.queue-text')).toHaveText('Edited while booting');
  await expect(composer.locator('.queue-resume')).toBeVisible();
  expect(await takes()).toEqual([]);
  await expect(transcript(page)).not.toContainText('Edited while booting');
  await composer.getByRole('button', { name: 'Resume', exact: true }).click();
  await expect(transcript(page)).toContainText('Edited while booting');
  expect(await takes()).toEqual(['saved resumed']);
});

test('concurrency dispatches a fresh follow-up after the only saved queue entry is removed during boot', async ({ page }) => {
  type QueueBoot = Window & {
    __releaseBootstrap?: () => void;
    __removeSaved: () => Promise<void>;
    __addFresh: () => Promise<void>;
    __queueReads?: string[][];
    __restartHolds?: string[];
  };
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.openThread', 'session-1');
    localStorage.setItem('pandacode.preview.queue', JSON.stringify([
      { id: 'saved', sessionId: 'session-1', position: 0, text: 'Saved before restart', attachments: [], createdAt: 1, updatedAt: 1 },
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
      .replace(queueRead, '$& if (args.sessionId === "session-1") (window.__queueReads ??= []).push(previewQueue().map(entry => entry.text));')
      .replace(queueHold, '$& if (args.held) (window.__restartHolds ??= []).push(args.sessionId);')
      + `
window.__removeSaved = async () => { await invoke('queue_remove', { id: 'saved' }); emit('queue-changed', { sessionId: 'session-1' }); };
window.__addFresh = async () => { await invoke('queue_add', { sessionId: 'session-1', text: 'Fresh follow-up during boot', attachments: [] }); emit('queue-changed', { sessionId: 'session-1' }); };
`;
    await route.fulfill({ response, body });
  });
  const reads = () => page.evaluate(() => (window as QueueBoot).__queueReads ?? []);
  await page.goto('/');
  await page.waitForFunction(() => typeof (window as QueueBoot).__releaseBootstrap === 'function');
  await page.evaluate(() => (window as QueueBoot).__removeSaved());
  await expect.poll(reads).toEqual([[]]);
  await page.evaluate(() => (window as QueueBoot).__addFresh());
  await expect.poll(reads).toEqual([[], ['Fresh follow-up during boot']]);
  await page.evaluate(() => (window as QueueBoot).__releaseBootstrap!());

  await expect(transcript(page)).toContainText('Fresh follow-up during boot');
  await expect(page.locator('#composer .queue-resume')).toHaveCount(0);
  expect(await page.evaluate(() => (window as QueueBoot).__restartHolds ?? [])).toEqual([]);
});

for (const outcome of ['resolves', 'rejects'] as const) {
  test(`concurrency keeps restart hold when an in-flight boot queue-changed ${outcome} after bootstrap_state`, async ({ page }) => {
    type LateQueueBoot = Window & {
      __releaseBootstrap?: () => void;
      __releaseQueueList?: (error?: string) => void;
      __queueTakes?: string[];
      __sentMessages?: { sessionId: string; text: string }[];
      __previewEmit: (name: string, payload: unknown) => void;
    };
    await page.addInitScript(() => {
      localStorage.setItem('pandacode.openThread', 'session-1');
      localStorage.setItem('pandacode.preview.queue', JSON.stringify([
        { id: 'saved', sessionId: 'session-1', position: 0, text: 'Saved before restart', attachments: [], createdAt: 1, updatedAt: 1 },
      ]));
    });
    await page.route('**/src/preview.ts*', async route => {
      const response = await route.fetch();
      const source = await response.text();
      const snapshot = 'result = { projects: projectList, sessions: sessionList, queues,';
      const queueRead = /case ["']queue_list["']\s*:/;
      const queueTake = /case ["']queue_take["']\s*:/;
      const sendMessage = /case ["']send_message["']\s*:\s*\{/;
      expect(source).toContain(snapshot);
      expect(source).toMatch(queueRead);
      expect(source).toMatch(queueTake);
      expect(source).toMatch(sendMessage);
      const body = source
        .replace(snapshot, 'await new Promise(resolve => { window.__releaseBootstrap = resolve; }); ' + snapshot)
        .replace(queueRead, `$&
          if (args.sessionId === "session-1" && !window.__queueListReleased) {
            const err = await new Promise(resolve => { window.__releaseQueueList = resolve; });
            window.__queueListReleased = true;
            if (err) throw new Error(err);
          }`)
        .replace(queueTake, '$& (window.__queueTakes ??= []).push(args.id);')
        .replace(sendMessage, '$& (window.__sentMessages ??= []).push({ sessionId: args.sessionId, text: args.text });');
      await route.fulfill({ response, body });
    });
    const takes = () => page.evaluate(() => (window as LateQueueBoot).__queueTakes ?? []);
    const sends = () => page.evaluate(() => (window as LateQueueBoot).__sentMessages ?? []);
    await page.goto('/');
    await page.waitForFunction(() => typeof (window as LateQueueBoot).__releaseBootstrap === 'function');
    // Populate sessions so dispatchQueue could immediately claim and send if the restart hold were dropped.
    await page.evaluate(() => (window as LateQueueBoot).__previewEmit('sessions-changed', {}));
    await expect(page.locator('#navigation .task-item[data-id="session-1"]')).toBeVisible();
    // Fire queue-changed while bootstrap_state is in flight, leaving queue_list pending.
    await page.evaluate(() => (window as LateQueueBoot).__previewEmit('queue-changed', { sessionId: 'session-1' }));
    await page.waitForFunction(() => typeof (window as LateQueueBoot).__releaseQueueList === 'function');
    // Resolve bootstrap_state FIRST, before queue_list finishes.
    await page.evaluate(() => (window as LateQueueBoot).__releaseBootstrap!());
    await expect(page.locator('html')).toHaveAttribute('data-ready', '');
    const composer = page.locator('#composer');
    await expect(composer.locator('.queue-text')).toHaveText('Saved before restart');
    await expect(composer.locator('.queue-resume')).toBeVisible();
    // Now settle the in-flight queue_list AFTER bootstrap_state has finished.
    await page.evaluate(err => (window as LateQueueBoot).__releaseQueueList!(err), outcome === 'rejects' ? 'Queue read failed' : undefined);
    await settlePaint(page);
    await expect(composer.locator('.queue-text')).toHaveText('Saved before restart');
    await expect(composer.locator('.queue-resume')).toBeVisible();
    expect(await takes()).toEqual([]);
    expect(await sends()).toEqual([]);
    await expect(transcript(page)).not.toContainText('Saved before restart');
    // Explicit Resume still dispatches the saved entry.
    await composer.getByRole('button', { name: 'Resume', exact: true }).click();
    await expect(transcript(page)).toContainText('Saved before restart');
    expect(await takes()).toEqual(['saved']);
    expect(await sends()).toHaveLength(1);
  });
}
