import { expect, test, type Page } from '@playwright/test';
import type { TeamSnapshot } from '../../src/architect-types';
import { prompt, transcript, checkRuntimeErrors, installConcurrency, selectTask, settlePaint } from '../helpers/concurrency';

checkRuntimeErrors();


test('concurrency boot refreshes a running thread whose reply finishes during bootstrap_state', async ({ page }) => {
  type BootFinishWindow = Window & {
    __releaseBootstrap?: () => void;
    __finishDuringBoot: () => void;
  };
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.openThread', 'session-1');
  });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const providersMarker = /const providers\s*=/;
    const snapshot = 'result = { projects: projectList, sessions: sessionList, queues,';
    expect(source).toMatch(providersMarker);
    expect(source).toContain(snapshot);
    const body = source
      .replace(providersMarker, `
        sessions[0].status = 'running';
        sessions[0].taskStage = 'in_progress';
        sessions[0].lastPromptAt = now - 5000;
        messages['session-1'] = [{ id: ++id, sessionId: 'session-1', role: 'user', content: 'Startup prompt', createdAt: now - 5000 }];
        const providers =
      `)
      .replace(snapshot, 'await new Promise(resolve => { window.__releaseBootstrap = resolve; }); ' + snapshot)
      + `
window.__finishDuringBoot = () => {
  messages['session-1'].push({ id: ++id, sessionId: 'session-1', role: 'assistant', content: 'Saved reply completed during startup.', createdAt: Date.now() });
  sessions[0].status = 'idle';
  sessions[0].taskStage = 'review';
  sessions[0].lastResponseAt = Date.now();
  agent({ sessionId: 'session-1', kind: 'done', text: '' });
};
`;
    await route.fulfill({ response, body });
  });
  await page.goto('/');
  await page.waitForFunction(() => typeof (window as BootFinishWindow).__releaseBootstrap === 'function');
  await page.evaluate(() => (window as BootFinishWindow).__finishDuringBoot());
  await page.evaluate(() => (window as BootFinishWindow).__releaseBootstrap!());
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await expect(prompt(page)).toHaveAttribute('data-session-id', 'session-1');
  await expect(transcript(page)).not.toHaveAttribute('data-running', /.*/);
  await expect(transcript(page)).toContainText('Saved reply completed during startup.');
});

test('concurrency replays approvals emitted before the startup task list arrives', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.openThread', 'session-1'));
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const snapshot = 'result = { projects: projectList, sessions: sessionList, queues,';
    expect(source).toContain(snapshot);
    await route.fulfill({ response, body: source.replace(snapshot, `
      await new Promise(resolve => { window.__releaseBootApproval = () => {
        agent({ sessionId: 'session-1', kind: 'approval', requestId: 'cancelled', text: 'Cancelled startup approval' });
        agent({ sessionId: 'session-1', kind: 'approval_cancelled', requestId: 'cancelled', text: '' });
        agent({ sessionId: 'session-1', kind: 'approval', requestId: 'waiting', text: 'Approve startup operation' });
        resolve();
      }; });
      ${snapshot}`) });
  });
  await page.goto('/');
  await page.waitForFunction(() => typeof (window as any).__releaseBootApproval === 'function');
  await page.evaluate(() => (window as any).__releaseBootApproval());
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await expect(prompt(page)).toHaveAttribute('data-session-id', 'session-1');
  await expect(page.locator('.approval-bar')).toHaveCount(1);
  await expect(page.locator('.approval-bar')).toContainText('Approve startup operation');
});

test('concurrency preserves hydrated worker details on same-revision Architect redraws', async ({ page }) => {
  const full: TeamSnapshot = {
    sessionId: 'session-1', revision: 1, round: 1, status: 'running', updatedAt: 1,
    config: { auto: true, workers: [], maxParallel: 2, maxRounds: 4, maxAssignments: 8, workspace: 'shared', summaryLimit: 1800 },
    workers: [{
      id: 'build', profileId: 'builder', name: 'Builder', provider: 'codex', model: '', sessionId: 'worker-build',
      status: 'running', assignment: 'Full assignment with its final instructions', summary: '',
      files: ['src/first.ts', 'src/last.ts'], dependsOn: [], attempt: 1, createdAt: 1, updatedAt: 1,
    }],
  };
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, `
      if (command === 'architect_get' && args.sessionId === 'session-1' && window.__workerFull) {
        (window.__workerReads ??= []).push(window.__workerFull.revision);
        return structuredClone(window.__workerFull);
      }
      switch (command) {
    `) + `\nwindow.__publishWorkerSnapshot = (lean, full) => {
      window.__workerFull = full;
      emit('architect-event', lean);
    };\n` });
  });
  await page.goto('/');
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await expect(prompt(page)).toHaveAttribute('data-session-id', 'session-1');
  const lean = { ...full, workers: [{ ...full.workers[0], assignment: 'Full assignment\n[Truncated]' }] };
  const publish = (preview: TeamSnapshot, snapshot: TeamSnapshot) => page.evaluate(
    ([preview, snapshot]) => (window as any).__publishWorkerSnapshot(preview, snapshot), [preview, snapshot],
  );
  await publish(lean, full);
  await page.locator('#agents-toggle').click();
  const panel = page.getByRole('dialog', { name: 'Workers', exact: true });
  await panel.locator('.architect-worker-row[data-worker-id="build"]').click();
  const assignment = panel.locator('.architect-assignment p');
  await expect(assignment).toHaveText(full.workers[0].assignment);

  await publish(lean, full);
  await settlePaint(page);
  await expect(assignment).toHaveText(full.workers[0].assignment);
  await page.evaluate(() => window.dispatchEvent(new Event('pandacode:team-mode')));
  await settlePaint(page);
  await expect(assignment).toHaveText(full.workers[0].assignment);

  const next = { ...full, revision: 2, workers: [{ ...full.workers[0], files: ['src/first.ts', 'src/scope-only.ts'] }] };
  await publish({ ...next, workers: [{ ...next.workers[0], files: ['src/first.ts'], filesTruncated: true }] }, next);
  await expect(panel.locator('.architect-assignment small')).toContainText('src/scope-only.ts');
  expect(await page.evaluate(() => (window as any).__workerReads)).toEqual([1, 2]);
});

test('concurrency reports hidden and restored visibility to set_visible_session', async ({ page }) => {
  await installConcurrency(page, 2);
  const visibility = () => page.evaluate(() => (window as any).__previewHints.visible as string | null);
  const visibleCalls = () => page.evaluate(() => ((window as any).__concurrent.calls as { command: string; sessionId?: string | null; secondarySessionId?: string | null }[])
    .filter(call => call.command === 'set_visible_session')
    .map(({ sessionId, secondarySessionId }) => ({ sessionId, secondarySessionId })));
  await expect.poll(visibility).toBe('session-1');

  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect.poll(visibility).toBeNull();
  expect((await visibleCalls()).at(-1)).toEqual({ sessionId: null, secondarySessionId: null });

  await page.evaluate(() => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => false });
    document.dispatchEvent(new Event('visibilitychange'));
  });
  await expect.poll(visibility).toBe('session-1');
  expect((await visibleCalls()).at(-1)).toEqual({ sessionId: 'session-1', secondarySessionId: null });
});

test('concurrency reports transcript cadence when switching workspace views and the Board side panel', async ({ page }) => {
  await installConcurrency(page, 2);
  const visibleSession = () => page.evaluate(() => (window as any).__previewHints?.visible as string | null | undefined);
  const switchView = async (name: string) => {
    await page.getByRole('button', { name: /^Workspace view: / }).click();
    await page.getByRole('menuitemradio', { name, exact: true }).click();
  };
  await expect.poll(visibleSession).toBe('session-1');
  await switchView('Board');
  await expect.poll(visibleSession).toBeNull();
  await selectTask(page, 1, 'board');
  await expect.poll(visibleSession).toBe('session-1');
  await page.getByRole('button', { name: 'Close task details' }).click();
  await expect.poll(visibleSession).toBeNull();
  await switchView('Conversation');
  await expect.poll(visibleSession).toBe('session-1');
  await switchView('GitHub');
  await expect.poll(visibleSession).toBeNull();
  await switchView('Conversation');
  await expect.poll(visibleSession).toBe('session-1');
});
