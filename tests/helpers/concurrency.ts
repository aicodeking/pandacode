import { expect, test, type Page } from '@playwright/test';
import type { TeamSnapshot } from '../../src/architect-types';


export type View = 'conversation' | 'board';
export const prompt = (page: Page) => page.getByRole('textbox', { name: 'Message your coding agent', exact: true });
export const live = (page: Page) => page.locator('#stream-region .live-text');
export const transcript = (page: Page) => page.getByRole('log', { name: 'Conversation', exact: true });
export const taskId = (index: number) => `session-${index}`;
export const runtimeErrors = new WeakMap<Page, string[]>();
export function checkRuntimeErrors() {

test.afterEach(async ({ page }) => { expect(runtimeErrors.get(page) ?? []).toEqual([]); });
}


// A controlled, in-memory harness: real app event handlers/renderers, no external agents.
export async function installConcurrency(page: Page, count = 12, historySession?: number): Promise<void> {
  const errors: string[] = []; runtimeErrors.set(page, errors); page.on('pageerror', error => errors.push(error.message));
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /switch \(command\) \{/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, `
      if (!window.__concurrent) {
        sessions = Array.from({ length: ${count} }, (_, index) => ({
          id: 'session-' + (index + 1), projectId: 'project-1', title: 'Concurrent task ' + (index + 1),
          provider: ['claude', 'codex', 'kimi'][index % 3], model: '', mode: 'ask', status: 'idle',
          createdAt: now - index, updatedAt: now - index, archived: false, worktreePath: null,
          resumeId: null, lastResponseAt: null, taskStage: 'pending', taskDescription: 'Prompt for task ' + (index + 1), completedAt: null
        }));
        for (const s of sessions) messages[s.id] = [];
        const history = sessions[${historySession ?? 0} - 1];
        if (history) messages[history.id].push({ id: ++id, sessionId: history.id, role: 'user', content: 'Saved prompt', createdAt: now });
        window.__concurrent = { tasks: {}, calls: [], holdSends: {}, releaseSends: {}, rejectSends: {}, holdReads: {}, releaseReads: {}, holdInspector: {}, releaseInspector: {}, rejectInspector: {}, failSelection: {}, holdHistory: {}, releaseHistory: {}, holdSnapshot: {}, releaseSnapshot: {}, rejectSnapshot: {}, holdApprovals: {}, releaseApprovals: {} };
      }
      const fixture = window.__concurrent;
      fixture.calls.push({ command, ...args });
      if (command === 'resolve_slash_command' && fixture.holdSideCommand === args.text) {
        await new Promise(resolve => { fixture.releaseSideCommand = resolve; });
        return { action: null, arguments: '' };
      }
      if (command === 'describe_folder' && fixture.holdFolder === args.path) {
        await new Promise(resolve => { fixture.releaseFolder = resolve; });
      }
      if (command === 'create_session' && args.draft && fixture.holdDraftCreation) {
        const error = await new Promise(resolve => { fixture.releaseDraftCreation = resolve; });
        if (error) throw new Error(error);
      }
      if (command === 'import_prompt_image' && fixture.holdImageImport && (fixture.holdImageImport === true || fixture.holdImageImport === args.name)) {
        const error = await new Promise(resolve => { fixture.releaseImageImport = resolve; });
        if (error) throw new Error(error);
        return { id: '0f8fad5b-d9cb-469f-a165-70867728950e', name: args.name ?? 'hydrating.png', width: 1, height: 1 };
      }
      if (command === 'open_thread' && fixture.holdBoardOpen === args.sessionId) {
        await new Promise(resolve => { fixture.releaseBoardOpen = resolve; });
      }
      if (fixture.failSelection[args.sessionId] === command) throw new Error('Controlled task load failed: ' + command);
      if (command === 'get_messages' && fixture.holdSnapshot[args.sessionId]) {
        const snapshot = { messages: structuredClone(messages[args.sessionId] ?? []), hasOlder: false };
        await new Promise((resolve, reject) => { fixture.releaseSnapshot[args.sessionId] = resolve; fixture.rejectSnapshot[args.sessionId] = () => reject(new Error('An older selection could not load history')); });
        return snapshot;
      }
      if (command === 'get_messages' && fixture.holdHistory[args.sessionId]) {
        await new Promise(resolve => { (fixture.releaseHistory[args.sessionId] ??= []).push(resolve); });
      }
      if (command === 'git_status' && fixture.holdInspector[args.sessionId]) {
        await new Promise((resolve, reject) => { fixture.releaseInspector[args.sessionId] = resolve; fixture.rejectInspector[args.sessionId] = () => reject(new Error('Controlled inspector load failed')); });
      }
      if (command === 'git_status' && fixture.inspectorFiles) return { ...checkoutGit(args.sessionId), files: [{ path: 'inspector-' + args.sessionId + '.ts', index: ' ', working: 'M' }] };
      if (command === 'read_file' && fixture.holdReads[args.sessionId]) {
        await new Promise(resolve => { fixture.releaseReads[args.sessionId] = resolve; });
      }
      if (command === 'send_message') {
        const s = session(args.sessionId);
        if (fixture.tasks[s.id]?.running) throw new Error('Duplicate task start');
        // A rejected first send leaves no saved message to publish the draft.
        if (s.draft && fixture.holdSends[s.id]) {
          delete fixture.holdSends[s.id];
          await new Promise((resolve, reject) => {
            fixture.releaseSends[s.id] = resolve;
            fixture.rejectSends[s.id] = () => reject(new Error('Controlled submission failed'));
          });
        }
        s.status = 'running'; s.taskStage = 'in_progress'; s.updatedAt = Date.now();
        messages[s.id].push({ id: ++id, sessionId: s.id, role: 'user', content: args.text, createdAt: Date.now() });
        let pending = '', sequence = 0;
        const persist = () => { if (pending) messages[s.id].push({ id: ++id, sessionId: s.id, role: 'assistant', content: pending, createdAt: Date.now() }); pending = ''; };
        fixture.tasks[s.id] = {
          running: true,
          push(text) { if (!this.running) return; pending += text; s.lastResponseAt = Date.now(); agent({ sessionId: s.id, kind: 'text', text }); },
          status() { agent({ sessionId: s.id, kind: 'status', text: 'Working on ' + s.title }); },
          tool() { const tool = { id: 'tool-' + s.id, name: 'Bash', input: 'npm test', output: 'Output chunk ' + (++sequence), status: 'running' }; agent({ sessionId: s.id, kind: 'tool', text: 'Bash', tool }); },
          approval() { s.status = 'waiting'; agent({ sessionId: s.id, kind: 'approval', requestId: 'same-request-id', text: 'Approve operation for ' + s.title }); },
          cancelApproval() { agent({ sessionId: s.id, kind: 'approval_cancelled', requestId: 'same-request-id', text: '' }); },
          done(stopped = false) { if (!this.running) return; persist(); this.running = false; finishTiming(s.id); s.status = 'idle'; s.taskStage = stopped ? 'in_progress' : 'review'; agent({ sessionId: s.id, kind: 'done', text: stopped ? 'Stopped' : '' }); },
        };
        agent({ sessionId: s.id, kind: 'status', text: 'Starting agent' });
        if (fixture.holdSends[s.id]) await new Promise((resolve, reject) => { fixture.releaseSends[s.id] = resolve; fixture.rejectSends[s.id] = () => { s.status = 'idle'; s.taskStage = 'pending'; fixture.tasks[s.id].running = false; reject(new Error('Controlled submission failed')); }; });
        return undefined;
      }
      if (command === 'stop_session') { fixture.tasks[args.sessionId].done(true); return undefined; }
      if (command === 'respond_approval') {
        if (fixture.holdApprovals[args.sessionId]) await new Promise(resolve => { fixture.releaseApprovals[args.sessionId] = resolve; });
        return undefined;
      }
      switch (command) {`) });
  });
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Concurrent task 1', { timeout: 25_000 });
}

export async function selectTask(page: Page, index: number, view: View): Promise<void> {
  if (view === 'board') await page.locator(`[data-action="board-open"][data-id="${taskId(index)}"]`).click();
  else await page.locator(`.task-item[data-id="${taskId(index)}"]`).click();
  await expect(prompt(page).and(page.locator(`[data-session-id="${taskId(index)}"]`))).toBeVisible();
}

export async function startTask(page: Page, index: number, view: View): Promise<void> {
  if (view === 'board') await page.locator(`[data-action="board-start"][data-id="${taskId(index)}"]`).click();
  else {
    await selectTask(page, index, view);
    await prompt(page).fill(`Prompt for task ${index}`);
    await prompt(page).press('Enter');
  }
  await expect.poll(() => page.evaluate(id => Boolean((window as any).__concurrent.tasks[id]?.running), taskId(index))).toBe(true);
}

export async function settlePaint(page: Page): Promise<void> {
  await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
}

export async function expectCompletedResponse(page: Page, text: string): Promise<void> {
  // turn_changes can materialize the final message before get_messages returns.
  // Verify one readable response without depending on its temporary stream slot.
  const response = transcript(page).locator('.agent-message .message-content').filter({ hasText: text });
  await expect(transcript(page).locator('.agent-message .message-content, .activity-commentary').filter({ hasText: text })).toHaveCount(1);
  await expect(response).toBeVisible();
  await expect(response).toHaveText(text);
  expect(await response.evaluate(element => Boolean(element.closest('.turn-activity')))).toBe(false);
}
