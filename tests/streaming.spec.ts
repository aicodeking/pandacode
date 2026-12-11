import { expect, test, type Page } from '@playwright/test';

type View = 'conversation' | 'board';
const prompt = (page: Page) => page.getByRole('textbox', { name: 'Message your coding agent', exact: true });
const live = (page: Page) => page.locator('#stream-region .live-text');
const transcript = (page: Page) => page.getByRole('log', { name: 'Conversation', exact: true });
const liveGroups = (page: Page) => page.locator('#stream-region details.tool-group');
const liveSequence = (page: Page) => page.locator('#stream-region .live-text, #stream-region [data-commentary], #stream-region details.tool-group').evaluateAll(nodes => nodes.map(node => {
  if (!node.matches('.tool-group')) return node.textContent?.trim();
  const count = node.querySelectorAll('.tool-activity').length;
  return `${count} tool${count === 1 ? '' : 's'}`;
}).filter(Boolean));

async function installControlledStreaming(page: Page): Promise<void> {
  await page.route('**/src/main.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    expect(source).toContain('function followTranscript() {');
    await route.fulfill({ response, body: source.replace('function followTranscript() {', 'function followTranscript() { window.__followCalls = (window.__followCalls || 0) + 1;') + `
      window.__scrollFixture = {
        follow: followTranscript,
        spring(now) { easeFollow(now); return followFrame; },
        reset() { cancelAnimationFrame(followFrame); followFrame = 0; stickToBottom = true; followVelocity = 0; followAt = 0; followStill = 0; },
        following() { return stickToBottom; }
      };
    ` });
  });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /switch \(command\) \{/;
    expect(source).toMatch(marker);
    const body = source.replace(marker, `
      if (command === 'get_messages' && args.sessionId === window.__streamFailMessages) throw new Error('Saved response is temporarily unavailable.');
      if (command === 'get_messages' && args.sessionId === window.__streamHoldMessages) {
        await new Promise(resolve => { window.__releaseStreamMessages = resolve; });
      }
      if (command === 'send_message') {
        const s = session(args.sessionId);
        s.status = 'running'; s.taskStage = 'in_progress'; s.updatedAt = Date.now();
        if (s.title === 'New conversation') s.title = args.text.slice(0, 48);
        messages[s.id] ??= [];
        messages[s.id].push({ id: ++id, sessionId: s.id, role: 'user', content: args.text, createdAt: Date.now() });
        let pending = '', liveTool, toolIndex = 0;
        const recordedTools = new Map();
        const persist = () => {
          if (!pending) return;
          messages[s.id].push({ id: ++id, sessionId: s.id, role: 'assistant', content: pending, createdAt: Date.now() });
          pending = '';
        };
        window.__streamFixtures ??= {};
        window.__streamFixtures[s.id] = {
          push(text) { pending += text; s.lastResponseAt = Date.now(); agent({ sessionId: s.id, kind: 'text', text }); },
          messageStart() { persist(); agent({ sessionId: s.id, kind: 'message_start', text: '' }); },
          startTool() {
            persist();
            // A command long enough to be clipped in the card, so the row keeps its full-data disclosure.
            liveTool = { id: 'controlled-background-' + s.id + '-' + ++toolIndex, name: 'Bash', status: 'running', input: 'npm test -- --reporter=' + 'verbose,'.repeat(60), output: '' };
            const liveToolMessage = { id: ++id, sessionId: s.id, role: 'tool', content: encodeTool(liveTool), createdAt: Date.now() };
            recordedTools.set(liveTool.id, { tool: liveTool, message: liveToolMessage });
            messages[s.id].push(liveToolMessage);
            agent({ sessionId: s.id, kind: 'tool', text: 'Bash', tool: { ...liveTool } });
            return liveTool.id;
          },
          updateTool(status, toolId = liveTool.id) {
            const record = recordedTools.get(toolId);
            record.tool.status = status; record.tool.output += 'More command output. ';
            record.message.content = encodeTool(record.tool);
            agent({ sessionId: s.id, kind: 'tool', text: 'Bash output', tool: { ...record.tool } });
          },
          tool() {
            persist();
            const activity = { id: 'controlled-read-' + s.id + '-' + ++toolIndex, name: 'Read', status: 'completed', input: 'README.md', output: 'Controlled fixture output.' };
            messages[s.id].push({ id: ++id, sessionId: s.id, role: 'tool', content: encodeTool(activity), createdAt: Date.now() });
            agent({ sessionId: s.id, kind: 'tool', text: 'Read completed', tool: activity });
            return activity.id;
          },
          done() {
            persist(); finishTiming(s.id); s.status = 'idle'; s.taskStage = 'review';
            agent({ sessionId: s.id, kind: 'done', text: '' });
          }
        };
        window.__latestStreamId = s.id;
        agent({ sessionId: s.id, kind: 'status', text: 'Starting agent' });
        return undefined;
      }
      switch (command) {`);
    await route.fulfill({ response, body });
  });
}

async function startTurn(page: Page, view: View, expandActivity = true): Promise<string> {
  if (view === 'board') {
    await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click();
    const board = page.getByRole('region', { name: 'Project board', exact: true });
    await board.getByRole('button', { name: 'Add task', exact: true }).click();
    await page.locator('#dialog').getByRole('textbox', { name: 'Task title', exact: true }).fill('Controlled streaming response');
    await page.locator('#dialog').getByRole('textbox', { name: 'Task description', exact: true }).fill('Controlled streaming response');
    await page.locator('#dialog').getByRole('button', { name: 'Add to pending', exact: true }).click();
    await page.getByRole('region', { name: 'Task details', exact: true }).getByRole('button', { name: 'Start task', exact: true }).click();
  } else {
    await page.getByRole('button', { name: 'New task ⌘ N', exact: true }).click();
    await expect(page.getByRole('heading', { name: /^What should we build in/ })).toBeVisible();
    await expect(prompt(page)).toBeEnabled();
    await prompt(page).fill('Controlled streaming response');
    await prompt(page).press('Enter');
  }
  await expect.poll(() => page.evaluate(() => (window as any).__latestStreamId ?? '')).not.toBe('');
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
  if (expandActivity) {
    const activity = page.locator('#stream-region .turn-activity');
    await expect(activity).toHaveCount(1);
    if (!await activity.evaluate((node: HTMLDetailsElement) => node.open)) await activity.locator('.turn-activity-summary').click();
  }
  return page.evaluate(() => (window as any).__latestStreamId);
}

async function push(page: Page, id: string, text: string): Promise<void> {
  await page.evaluate(({ id, text }) => (window as any).__streamFixtures[id].push(text), { id, text });
}

async function finish(page: Page, id: string): Promise<void> {
  await page.evaluate(id => (window as any).__streamFixtures[id].done(), id);
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeHidden();
  await expect(prompt(page)).toBeEnabled();
}

test.describe('streamed responses', () => {
  test.beforeEach(async ({ page }) => {
    await installControlledStreaming(page);
    await page.goto('/');
    await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  });

  test('live tool activity stays open regardless of Settings and preserves manual disclosure choices during updates', async ({ page }) => {
    const id = await startTurn(page, 'conversation', false);
    const activity = page.locator('#stream-region .turn-activity');
    const tools = activity.locator('details.tool-trace');
    const openTools = () => tools.evaluateAll(list => list.flatMap((tool, i) => (tool as HTMLDetailsElement).open ? [i] : []));
    await expect(activity).toHaveAttribute('open', '');
    await page.evaluate(id => { const fixture = (window as any).__streamFixtures[id]; for (let i = 0; i < 6; i++) fixture.tool(); }, id);
    await expect(liveGroups(page)).toHaveCount(2);
    // Live steps hang off the rail: every group is open, its summary hidden, and the two newest results show their cards.
    await expect(activity.locator('.tool-group[open]')).toHaveCount(2);
    await expect(liveGroups(page).first().locator('.tool-group-summary')).toBeHidden();
    await expect.poll(openTools).toEqual([4, 5]);
    await page.keyboard.press('Meta+,');
    await page.getByRole('tab', { name: 'General', exact: true }).click();
    await page.getByRole('checkbox', { name: 'Expand tool activity', exact: true }).check();
    await page.getByRole('button', { name: 'Back to the workspace', exact: true }).click();
    await expect(activity).toHaveAttribute('open', '');
    await expect(activity.locator('.tool-group[open]')).toHaveCount(2);
    // A step the reader opens by hand stays open through new text and new tools.
    await tools.first().locator(':scope > summary').click();
    await expect(tools.first()).toHaveAttribute('open', '');
    await push(page, id, 'Another response.');
    await page.evaluate(id => (window as any).__streamFixtures[id].tool(), id);
    await expect(liveGroups(page)).toHaveCount(3);
    await expect(tools.first()).toHaveAttribute('open', '');
    await expect(liveGroups(page).last()).toHaveAttribute('open', '');
    await page.keyboard.press('Meta+,');
    await page.getByRole('tab', { name: 'General', exact: true }).click();
    await page.getByRole('checkbox', { name: 'Expand tool activity', exact: true }).uncheck();
    await page.getByRole('button', { name: 'Back to the workspace', exact: true }).click();
    await expect(activity).toHaveAttribute('open', '');
    await expect(tools.first()).toHaveAttribute('open', '');
    await push(page, id, 'Final answer stays visible.');
    await expect(live(page)).toBeVisible();
    await expect(tools.first()).toHaveAttribute('open', '');
    await finish(page, id);
    await expect(transcript(page).getByText('Final answer stays visible.', { exact: true })).toBeVisible();
    await startTurn(page, 'conversation', false);
    await expect(page.locator('#stream-region .turn-activity')).toHaveAttribute('open', '');
  });

  test('a running thread opened again shows the steps it ran off screen, from its saved rows', async ({ page }) => {
    // The app drops an off-screen thread's live events; the preview keeps them unless asked to drop them as the app does.
    await page.route('**/src/main.ts*', async route => {
      const response = await route.fetch();
      const source = await response.text();
      const marker = 'const hiddenStream = !preview &&';
      expect(source).toContain(marker);
      await route.fulfill({ response, body: source.replace(marker, 'const hiddenStream = (!preview || window.__dropHiddenStreams) &&') });
    });
    await page.addInitScript(() => { (window as any).__dropHiddenStreams = true; });
    await page.reload();
    await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
    const id = await startTurn(page, 'conversation');
    const fixture = (call: string) => page.evaluate(({ id, call }) => (window as any).__streamFixtures[id][call](), { id, call });
    await push(page, id, 'Looking around first.');
    await fixture('tool'); await fixture('tool');
    const steps = page.locator('#stream-region .live-tools [data-tool-key^="tool:controlled-read-"]');
    await expect(steps).toHaveCount(2);
    // Off screen, the live card drops what the agent does (main.ts hiddenStream); the backend still saves each row.
    await page.locator('#navigation .task-item').filter({ hasText: 'Make search feel instant' }).first().click();
    await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
    await fixture('tool');
    await push(page, id, 'Now the tests.');
    await fixture('messageStart');
    await fixture('tool'); await fixture('tool');
    await page.locator(`#navigation .task-item[data-id="${id}"]`).click();
    await expect(steps).toHaveCount(5);
    await expect(page.locator('#stream-region .activity-limit')).toHaveCount(0);
    // The narration said off screen is back once: the newest stays in the card's reply, as when watched live.
    await expect(page.locator('#stream-region').getByText('Now the tests.', { exact: true })).toHaveCount(1);
    // New steps after the return join the restored ones without repeating them.
    await fixture('tool');
    await expect(steps).toHaveCount(6);
    await finish(page, id);
    await expect(transcript(page).locator('[data-tool-key*="controlled-read-"]')).toHaveCount(6);
  });

  test('keeps the latest streaming narrative before tools when older activity is trimmed', async ({ page }) => {
    const id = await startTurn(page, 'conversation');
    await push(page, id, 'I’m checking all project files.');
    await expect(live(page)).toHaveText('I’m checking all project files.');
    const originalResponse = await live(page).elementHandle();
    await page.evaluate(id => {
      const fixture = (window as any).__streamFixtures[id];
      for (let i = 0; i < 35; i++) fixture.tool();
    }, id);
    await expect(page.locator('#stream-region .activity-limit')).toBeVisible();
    await expect(live(page)).toBeVisible();
    expect(await originalResponse!.evaluate(node => node === document.querySelector('#stream-region .live-text'))).toBe(true);
    await expect.poll(async () => (await liveSequence(page)).at(-1)).toBe('I’m checking all project files.');
    const retainedTools = await page.locator('#stream-region .tool-activity').count();
    expect(retainedTools).toBeGreaterThan(0);
    expect(retainedTools).toBeLessThanOrEqual(30);
    await expect(page.locator('#stream-region .live-text, #stream-region [data-commentary]').filter({ hasText: 'I’m checking all project files.' })).toHaveCount(1);
    await finish(page, id);
    await expect(transcript(page).locator('.tool-activity')).toHaveCount(35);
  });

  test('open links and code spans render at once instead of waiting for their closing syntax', async ({ page }) => {
    const id = await startTurn(page, 'conversation', false);
    await push(page, id, 'Read [the guide');
    await expect(live(page).locator('.md-open-link')).toHaveText('the guide');
    await expect(live(page)).toHaveText('Read the guide');
    await push(page, id, '](https://exa');
    await expect(live(page)).toHaveText('Read the guide');
    await push(page, id, 'mple.com) then run `npm te');
    await expect(live(page).locator('a')).toHaveAttribute('href', 'https://example.com');
    await expect(live(page).locator('code')).toHaveText('npm te');
    await push(page, id, 'st`.\n\n```\nconst a = list[0');
    await expect(live(page).locator('pre')).toContainText('list[0');
    await finish(page, id);
  });

  for (const view of ['conversation', 'board'] as const) {
    test(`keeps ${view} streaming narratives chronological around compact tool groups and late updates`, async ({ page }) => {
      const id = await startTurn(page, view);
      await push(page, id, 'Inspecting **the project**.');
      await expect(live(page)).toHaveText('Inspecting the project.');
      const generating = page.locator('#stream-region .streaming-label');
      await expect(generating).toBeVisible();
      const originalResponse = await live(page).elementHandle();
      const firstToolId = await page.evaluate(id => {
        const fixture = (window as any).__streamFixtures[id];
        const first = fixture.startTool(); fixture.tool();
        return first;
      }, id);
      await expect(liveGroups(page)).toHaveCount(1);
      // The summary names both started calls and tallies the one still running.
      await expect(liveGroups(page).first().locator('.tool-group-label')).toHaveText('Ran tests and read 1 file');
      await expect(liveGroups(page).first().locator('.tool-group-status')).toHaveText(' · 1 running');
      // Live groups are the open step rail; the header carries the running sentence instead of a group summary.
      await expect(liveGroups(page).first()).toHaveAttribute('open', '');
      await expect(liveGroups(page).first().locator('.tool-group-summary')).toBeHidden();
      await expect(live(page)).toBeVisible();
      await expect(generating).toBeHidden();
      await expect(page.locator('#stream-region .turn-activity')).toHaveAttribute('open', '');
      // The latest text stays in the reply, under the steps.
      await expect.poll(() => liveSequence(page)).toEqual(['2 tools', 'Inspecting the project.']);

      await push(page, id, 'Found **one** issue.');
      await expect(live(page)).toHaveText('Found one issue.');
      await expect(generating).toBeVisible();
      await expect(page.locator('#stream-region [data-commentary]')).toBeVisible();
      await expect(page.locator('#stream-region [data-commentary]')).toHaveText('Inspecting the project.');
      const thirdToolId = await page.evaluate(id => (window as any).__streamFixtures[id].startTool(), id);
      await expect(liveGroups(page)).toHaveCount(2);
      await expect(liveGroups(page).last().locator('.tool-group-label')).toHaveText('Running tests…');
      await expect(liveGroups(page).last()).toHaveAttribute('open', '');
      await expect(generating).toBeHidden();
      await expect.poll(() => liveSequence(page)).toEqual(['Inspecting the project.', '2 tools', '1 tool', 'Found one issue.']);
      expect(await originalResponse!.evaluate(node => node === document.querySelector('#stream-region .live-text'))).toBe(true);

      const firstGroup = liveGroups(page).first();
      const firstTool = page.locator(`#stream-region .tool-activity[data-tool-key="tool:${firstToolId}"]`);
      // Steps narrated past fold to their summary in the conversation and stay folded as new work arrives.
      if (view === 'conversation') {
        await expect(firstGroup).not.toHaveAttribute('open', '');
        await expect(firstGroup.locator('.tool-group-summary')).toBeVisible();
        await page.evaluate(({ id, thirdToolId }) => (window as any).__streamFixtures[id].updateTool('running', thirdToolId), { id, thirdToolId });
        await expect(firstGroup).not.toHaveAttribute('open', '');
        await expect(firstTool).not.toHaveAttribute('open', '');
        await firstGroup.locator('.tool-group-summary').click();
      }
      await expect(firstGroup).toHaveAttribute('open', '');
      await firstTool.locator(':scope > summary').click();
      await firstTool.locator('.tool-trace-raw > summary').click();
      await page.evaluate(({ id, toolId }) => (window as any).__streamFixtures[id].updateTool('running', toolId), { id, toolId: firstToolId });
      await expect(firstGroup).toHaveAttribute('open', '');
      await expect(firstTool).toHaveAttribute('open', '');
      await expect(firstTool.locator('[data-tool-section="output"] pre')).toHaveText('More command output.');
      await expect(firstTool.locator('[data-tool-section="output"] pre')).toBeVisible();
      await expect(page.locator('#stream-region .tool-activity')).toHaveCount(3);
      await expect.poll(() => liveSequence(page)).toEqual(['Inspecting the project.', '2 tools', '1 tool', 'Found one issue.']);

      await push(page, id, 'The fix is ready.');
      await expect(live(page)).toHaveText('The fix is ready.');
      await expect(generating).toBeVisible();
      await expect(page.locator('#stream-region [data-commentary]')).toHaveCount(2);
      for (const commentary of await page.locator('#stream-region [data-commentary]').all()) await expect(commentary).toBeVisible();
      await page.evaluate(({ id, firstToolId, thirdToolId }) => {
        const fixture = (window as any).__streamFixtures[id];
        fixture.updateTool('completed', firstToolId); fixture.updateTool('completed', thirdToolId);
      }, { id, firstToolId, thirdToolId });
      await expect(firstTool).toHaveAttribute('data-tool-status', 'completed');
      await expect(firstGroup).toHaveAttribute('open', '');
      await expect(firstTool).toHaveAttribute('open', '');
      await expect(liveGroups(page).last()).toHaveAttribute('open', '');
      await expect.poll(() => liveSequence(page)).toEqual(['Inspecting the project.', '2 tools', 'Found one issue.', '1 tool', 'The fix is ready.']);
      await expect(page.locator('#stream-region .tool-activity')).toHaveCount(3);

      await finish(page, id);
      await expect(generating).toBeHidden();
      await expect(transcript(page).locator('.tool-activity')).toHaveCount(3);
      await expect(transcript(page).locator('.tool-group')).toHaveCount(2);
      for (const text of ['Inspecting the project.', 'Found one issue.', 'The fix is ready.']) {
        await expect(transcript(page).locator('.message-content, [data-commentary]').filter({ hasText: text })).toHaveCount(1);
      }
      await expect(transcript(page).locator('.message-content').filter({ hasText: 'The fix is ready.' })).toBeVisible();
      const savedTool = transcript(page).locator(`.tool-activity[data-tool-key="tool:${firstToolId}"]`);
      await expect(savedTool).toHaveAttribute('open', '');
      await expect(savedTool.locator('[data-tool-section="output"] pre')).toBeVisible();
      if (view === 'board') {
        for (const text of ['Inspecting the project.', 'Found one issue.']) {
          await expect(transcript(page).locator('.message-content').filter({ hasText: text })).toBeVisible();
        }
      }
    });

    test(`splits ${view} streaming tools into batches of five and starts a new group after a response`, async ({ page, browserName }) => {
      const id = await startTurn(page, view);
      await push(page, id, 'I’m checking the project files.');
      await expect(live(page)).toBeVisible();
      await page.evaluate(id => {
        const fixture = (window as any).__streamFixtures[id];
        for (let i = 0; i < 6; i++) fixture.tool();
      }, id);
      await expect(liveGroups(page).locator('.tool-group-label')).toHaveText(['Read 5 files', 'Read 1 file']);
      await expect.poll(() => liveSequence(page)).toEqual(['5 tools', '1 tool', 'I’m checking the project files.']);

      await push(page, id, 'The files look good. I’m checking one last detail.');
      await page.evaluate(id => (window as any).__streamFixtures[id].tool(), id);
      await expect(liveGroups(page).locator('.tool-group-label')).toHaveText(['Read 5 files', 'Read 1 file', 'Read 1 file']);
      await expect.poll(() => liveSequence(page)).toEqual(['I’m checking the project files.', '5 tools', '1 tool', '1 tool', 'The files look good. I’m checking one last detail.']);
      await expect(page.locator('#stream-region .tool-activity')).toHaveCount(7);
      // In the conversation, groups the agent narrated past fold to their summary; the board keeps every group open.
      const groups = await liveGroups(page).all();
      for (const [index, group] of groups.entries()) {
        if (view === 'board' || index === groups.length - 1) await expect(group).toHaveAttribute('open', '');
        else await expect(group).not.toHaveAttribute('open', '');
      }
      await expect(page.locator('#stream-region [data-commentary]')).toBeVisible();
      await expect(live(page)).toBeVisible();
      if (view === 'board') {
        // Narration lines up with the turn header the step rail hangs from.
        // In the turn card the header row is padded, so the line to meet is its label's start, not the row's edge.
        const groupLeft = (await page.locator('#stream-region .turn-activity-summary .turn-activity-label').boundingBox())!.x;
        expect(Math.abs((await page.locator('#stream-region [data-commentary] p').first().boundingBox())!.x - groupLeft)).toBeLessThanOrEqual(1);
      }
      await page.screenshot({ path: `/private/tmp/pandacode-chronological-tools-${view}-${browserName}.png` });
      await finish(page, id);
      await expect(transcript(page).locator('.tool-group-label')).toHaveText(['Read 5 files', 'Read 1 file', 'Read 1 file']);
      await expect.poll(() => transcript(page).locator('.turn-activity-body .message-content, .turn-activity-body .tool-group').evaluateAll(nodes => nodes.map(node => node.matches('.tool-group')
        ? node.querySelector('.tool-group-label')?.textContent
        : node.textContent?.trim()))).toEqual(['I’m checking the project files.', 'Read 5 files', 'Read 1 file', 'The files look good. I’m checking one last detail.', 'Read 1 file']);
    });

    test(`shows partial Markdown in ${view} before completion and keeps the response and dropdown steady`, async ({ page }) => {
      const id = await startTurn(page, view);
      await push(page, id, '**Visible** response');
      await expect(live(page)).toBeVisible();
      await expect(live(page).locator('strong')).toHaveText('Visible');
      await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
      await page.getByRole('button', { name: 'Filter projects', exact: true }).click();
      const menu = page.getByRole('dialog', { name: 'Filter projects', exact: true });
      await expect(menu).toHaveAttribute('data-popover-state', 'open');
      await page.evaluate(() => {
        const output = document.querySelector('.live-text')!;
        const selected = output.querySelector('strong')!.firstChild!;
        const range = document.createRange(); range.setStart(selected, 0); range.setEnd(selected, 7);
        const selection = window.getSelection()!; selection.removeAllRanges(); selection.addRange(range);
        (window as any).__streamPresentation = {
          output, selected, article: output.closest('article'), composer: document.querySelector('#composer'),
          menu: document.querySelector('.choice-menu'), rows: [...document.querySelectorAll('.choice-menu-option')]
        };
      });
      await push(page, id, '\n\nThe update is `ready`.');
      await expect(live(page).locator('code')).toHaveText('ready');
      await expect(live(page)).toContainText('Visible response');
      await expect(menu).toHaveAttribute('data-popover-state', 'open');
      const stable = await page.evaluate(() => {
        const saved = (window as any).__streamPresentation;
        const rows = [...document.querySelectorAll('.choice-menu-option')];
        return {
          output: saved.output === document.querySelector('.live-text'),
          article: saved.article === document.querySelector('.live-text')?.closest('article'),
          composer: saved.composer === document.querySelector('#composer'),
          menu: saved.menu === document.querySelector('.choice-menu'),
          rows: rows.length === saved.rows.length && rows.every((row, index) => row === saved.rows[index]),
          selectedText: window.getSelection()?.toString(),
          selectedNode: saved.selected.isConnected,
        };
      });
      expect(stable).toEqual({ output: true, article: true, composer: true, menu: true, rows: true, selectedText: 'Visible', selectedNode: true });
      await page.keyboard.press('Escape');
      await finish(page, id);
      await expect(transcript(page).locator('.agent-message')).toHaveCount(1);
      await expect(transcript(page).locator('.agent-message strong').filter({ hasText: 'Visible' })).toHaveCount(1);
      await expect(transcript(page).locator('.agent-message code')).toHaveText('ready');
    });

    test(`keeps the last ${view} chunk visible when completion arrives before saved history`, async ({ page }) => {
      const id = await startTurn(page, view);
      await push(page, id, 'The first part is visible. ');
      await expect(live(page)).toContainText('The first part is visible.');
      await page.evaluate(id => {
        (window as any).__streamHoldMessages = id;
        (window as any).__streamFixtures[id].push('This final part must stay visible.');
        (window as any).__streamFixtures[id].done();
      }, id);
      await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseStreamMessages)).toBe('function');
      await expect(transcript(page)).toContainText('The first part is visible. This final part must stay visible.');
      await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeHidden();
      await page.evaluate(() => { (window as any).__streamHoldMessages = null; (window as any).__releaseStreamMessages(); });
      await expect(transcript(page).locator('.agent-message')).toHaveCount(1);
      await expect(transcript(page).locator('.agent-message .message-content')).toHaveText('The first part is visible. This final part must stay visible.');
      await expect(prompt(page)).toBeEnabled();
    });

    test(`keeps separate assistant messages in ${view} without repeating their saved snapshots`, async ({ page }) => {
      const id = await startTurn(page, view);
      await push(page, id, 'First assistant message.');
      await expect(live(page)).toHaveText('First assistant message.');
      await page.evaluate(id => {
        (window as any).__streamFixtures[id].messageStart();
        return new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
      }, id);
      await expect(live(page)).toBeVisible();
      await expect(live(page)).toHaveText('First assistant message.');
      await expect(page.locator('#stream-region [data-commentary]')).toHaveCount(0);
      await push(page, id, 'Second assistant message.');
      await expect(live(page)).toHaveText('Second assistant message.');
      await expect(transcript(page)).toContainText('First assistant message.');
      await finish(page, id);
      await expect(transcript(page).locator('.agent-message')).toHaveCount(2);
      await expect(transcript(page).locator('.agent-message .message-content')).toHaveText(['First assistant message.', 'Second assistant message.']);
    });

    test(`keeps the latest ${view} message visible through tools until new response text replaces it`, async ({ page }) => {
      const id = await startTurn(page, view);
      await push(page, id, 'Inspecting **the project**.');
      await expect(live(page)).toHaveText('Inspecting the project.');
      await page.evaluate(() => {
        (window as any).__retainedResponse = {
          article: document.querySelector('#stream-region .live-message'),
          output: document.querySelector('#stream-region .live-text'),
        };
      });
      await page.evaluate(id => (window as any).__streamFixtures[id].tool(), id);
      await expect(page.locator('#stream-region .live-tools .tool-activity')).toHaveCount(1);
      await expect(live(page)).toBeVisible();
      await expect(live(page)).toHaveText('Inspecting the project.');
      await expect(page.locator('#stream-region [data-commentary]')).toHaveCount(0);
      await page.evaluate(id => {
        const fixture = (window as any).__streamFixtures[id];
        fixture.messageStart(); fixture.messageStart(); fixture.push('');
        return new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
      }, id);
      await expect(live(page)).toBeVisible();
      await expect(live(page)).toHaveText('Inspecting the project.');
      await expect(page.locator('#stream-region [data-commentary]')).toHaveCount(0);
      expect(await page.evaluate(() => {
        const saved = (window as any).__retainedResponse;
        return saved.article === document.querySelector('#stream-region .live-message')
          && saved.output === document.querySelector('#stream-region .live-text');
      })).toBe(true);

      await push(page, id, 'Found **one** issue.');
      await expect(live(page)).toHaveText('Found one issue.');
      await expect(live(page).locator('strong')).toHaveText('one');
      await expect(page.locator('#stream-region [data-commentary]')).toHaveCount(1);
      await expect(page.locator('#stream-region [data-commentary]')).toHaveText('Inspecting the project.');
      expect(await page.evaluate(() => {
        const saved = (window as any).__retainedResponse;
        return saved.article === document.querySelector('#stream-region .live-message')
          && saved.output === document.querySelector('#stream-region .live-text');
      })).toBe(true);
      await push(page, id, ' Fixing it now.');
      await expect(live(page)).toHaveText('Found one issue. Fixing it now.');
      await finish(page, id);
      await expect(transcript(page).locator('.agent-message .message-content').filter({ hasText: 'Found one issue. Fixing it now.' })).toHaveCount(1);
    });

    test(`finalizes a retained ${view} message once when work ends without another response`, async ({ page }) => {
      const id = await startTurn(page, view);
      await push(page, id, 'The update is ready for review.');
      await expect(live(page)).toHaveText('The update is ready for review.');
      await page.evaluate(id => (window as any).__streamFixtures[id].tool(), id);
      await expect(page.locator('#stream-region .live-tools .tool-activity')).toHaveCount(1);
      await expect(live(page)).toHaveText('The update is ready for review.');
      await page.evaluate(id => {
        (window as any).__streamHoldMessages = id;
        (window as any).__streamFixtures[id].done();
      }, id);
      await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseStreamMessages)).toBe('function');
      await expect(transcript(page).locator('.message-content, [data-commentary]').filter({ hasText: 'The update is ready for review.' })).toHaveCount(1);
      await page.evaluate(() => { (window as any).__streamHoldMessages = null; (window as any).__releaseStreamMessages(); });
      await expect(prompt(page)).toBeEnabled();
      await expect(transcript(page).locator('.message-content, [data-commentary]').filter({ hasText: 'The update is ready for review.' })).toHaveCount(1);
    });

    test(`keeps the completed ${view} response readable and retries a failed history handoff`, async ({ page }) => {
      const id = await startTurn(page, view);
      await push(page, id, 'The completed response must remain readable.');
      await expect(live(page)).toHaveText('The completed response must remain readable.');
      await page.evaluate(id => {
        (window as any).__streamFailMessages = id;
        (window as any).__streamFixtures[id].done();
      }, id);
      const retry = page.getByRole('button', { name: 'Retry loading response', exact: true });
      await expect(retry).toBeVisible();
      // A recorded turn boundary can move the final text into the completed
      // transcript before the authoritative history handoff succeeds.
      const retained = transcript(page).locator('.agent-message .message-content').filter({ hasText: 'The completed response must remain readable.' });
      await expect(retained).toHaveCount(1);
      await expect(retained).toBeVisible();
      await expect(retained).toHaveText('The completed response must remain readable.');
      await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeHidden();
      await expect(prompt(page)).toBeDisabled();
      await page.evaluate(() => { (window as any).__streamFailMessages = null; });
      await retry.click();
      await expect(retry).toBeHidden();
      await expect(prompt(page)).toBeEnabled();
      await expect(transcript(page).locator('.agent-message')).toHaveCount(1);
      await expect(transcript(page).locator('.agent-message .message-content')).toHaveText('The completed response must remain readable.');
    });

    test(`keeps the ${view} response intact when a running tool sends late output and completes`, async ({ page }) => {
      const id = await startTurn(page, view);
      await page.evaluate(id => (window as any).__streamFixtures[id].startTool(), id);
      await push(page, id, 'The response began while the command was running. ');
      await expect(live(page)).toHaveText('The response began while the command was running.');
      await page.evaluate(id => (window as any).__streamFixtures[id].updateTool('running'), id);
      await expect(live(page)).toBeVisible();
      await expect(live(page)).toContainText('The response began while the command was running.');
      await page.evaluate(id => (window as any).__streamFixtures[id].updateTool('completed'), id);
      await expect(live(page)).toBeVisible();
      await expect(live(page)).toContainText('The response began while the command was running.');
      await push(page, id, 'The same response continues after it completes.');
      await finish(page, id);
      await expect(transcript(page).locator('.agent-message')).toHaveCount(1);
      await expect(transcript(page).locator('.agent-message .message-content')).toHaveText('The response began while the command was running. The same response continues after it completes.');
    });
  }

  test('keeps receiving text when switching views and tasks without mixing their responses', async ({ page }) => {
    const id = await startTurn(page, 'conversation');
    await push(page, id, 'First stream segment. ');
    await expect(live(page)).toContainText('First stream segment.');
    await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click();
    await push(page, id, 'Arrived with the panel closed. ');
    await page.locator(`[data-action="board-open"][data-id="${id}"]`).click();
    await expect(live(page)).toContainText('First stream segment. Arrived with the panel closed.');
    await page.getByRole('button', { name: 'Open task: Explore the project', exact: true }).click();
    await push(page, id, 'Arrived in the background. ');
    await expect(transcript(page)).not.toContainText('First stream segment.');
    await expect(transcript(page)).toContainText('The project is a small native workspace');
    await page.getByRole('button', { name: /^Workspace view: / }).click(); await page.getByRole('menuitemradio', { name: 'Conversation', exact: true }).click();
    await page.locator(`.task-item[data-id="${id}"]`).click();
    await expect(live(page)).toContainText('First stream segment. Arrived with the panel closed. Arrived in the background.');
    await push(page, id, 'Final segment.');
    await finish(page, id);
    await expect(transcript(page).locator('.agent-message')).toHaveCount(1);
    await expect(transcript(page).locator('.agent-message .message-content')).toHaveText('First stream segment. Arrived with the panel closed. Arrived in the background. Final segment.');
  });

  test('shows streamed Board comments around tool work and finalizes each comment once', async ({ page }) => {
    const id = await startTurn(page, 'board');
    await push(page, id, 'Inspecting the project.');
    await expect(live(page)).toHaveText('Inspecting the project.');
    await page.evaluate(id => (window as any).__streamFixtures[id].tool(), id);
    await expect(live(page)).toBeVisible();
    await expect(live(page)).toHaveText('Inspecting the project.');
    await expect(transcript(page).locator('[data-commentary]')).toHaveCount(0);
    await push(page, id, 'Found **one** issue.');
    await expect(live(page).locator('strong')).toHaveText('one');
    await expect(transcript(page).locator('[data-commentary]')).toHaveCount(1);
    await expect(transcript(page).locator('[data-commentary]')).toContainText('Inspecting the project.');
    await expect(transcript(page).locator('[data-commentary]')).toBeVisible();
    await finish(page, id);
    await expect(transcript(page).locator('.agent-message')).toHaveCount(2);
    await expect(transcript(page).locator('.agent-message .message-content')).toHaveText(['Inspecting the project.', 'Found one issue.']);
  });

  test('sanitizes untrusted streamed Markdown before completion and keeps external links isolated', async ({ page }) => {
    const id = await startTurn(page, 'conversation');
    // Raw HTML is never interpreted (the Markdown engine keeps it as text); Markdown links are.
    await push(page, id, '<img src="x" onerror="window.__unsafeStream = true"><button data-action="archive-task">Archive task</button><input id="prompt" name="title"><a id="dialog" data-action="archive-task" href="javascript:window.__unsafeStream=true">Unsafe link</a><script>window.__unsafeStream = true</script>\n\n[Safe link](https://example.com) and [Unsafe markdown](javascript:window.__unsafeStream=true)');
    await expect(live(page)).toContainText('<script>window.__unsafeStream = true</script>');
    const safeLink = live(page).getByRole('link', { name: 'Safe link', exact: true });
    await expect(safeLink).toBeVisible();
    await expect(safeLink).toHaveAttribute('href', 'https://example.com');
    await expect(safeLink).toHaveAttribute('target', '_blank');
    await expect(safeLink).toHaveAttribute('rel', 'noopener noreferrer');
    await expect(live(page).locator('img,script,button,input,form,[data-action],[id],[name],[onclick],[onerror]')).toHaveCount(0);
    await expect(live(page).locator('a[href^="javascript"]')).toHaveCount(0);
    expect(await page.evaluate(() => (window as any).__unsafeStream)).toBeUndefined();
    await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
    await finish(page, id);
    await expect(transcript(page).locator('.agent-message .message-content').getByRole('link', { name: 'Safe link', exact: true })).toBeVisible();
    expect(await page.evaluate(() => (window as any).__unsafeStream)).toBeUndefined();
  });
});

test('response file links resolve in batches, preserve web links and remain steady while streaming', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await page.evaluate(async () => {
    // Vite may keep a timestamped dependency after another test edits the app.
    const source = await (await fetch('/src/dom.ts')).text();
    const files = await import(source.match(/from ["']([^"']*file-links\.ts[^"']*)["']/)![1]);
    const { streamMarkdown } = await import('/src/streaming-markdown.ts');
    const fixture = (window as any).__fileLinks = { calls: [] as any[], clicks: [] as any[], current: { projectId: 'alpha', sessionId: 'task-one' } };
    files.configureFileLinks({
      context: () => fixture.current,
      resolve: async (context: any, paths: string[]) => {
        fixture.calls.push({ context, paths });
        return paths.filter(path => ['index.html', 'logo.svg', 'src/app.ts', '/workspace/index.html', 'docs/design notes.md'].includes(path)).map(input => ({ input, path: input, previewable: /\.(html|svg)$/.test(input) }));
      },
      open: (context: any, file: any) => { fixture.clicks.push({ context, file }); },
    });
    const target = document.createElement('div'); target.id = 'file-link-fixture'; document.body.append(target);
    fixture.target = target; fixture.stream = streamMarkdown;
    fixture.value = 'Open `index.html`, logo.svg and [source](src/app.ts:12), [local page](file:///workspace/index.html) and [design notes](docs/design%20notes.md). Keep [the docs](https://example.com/guide.html) and missing.html.\n\n```js\nconst file = "index.html";\n```';
    streamMarkdown(target, fixture.value);
  });
  const output = page.locator('#file-link-fixture');
  await expect(output.locator('.workspace-file-link')).toHaveCount(5);
  await expect(output.locator('a[href="https://example.com/guide.html"]')).toHaveAttribute('target', '_blank');
  await expect(output.locator('pre .workspace-file-link')).toHaveCount(0);
  await expect(output).toContainText('missing.html');
  await page.evaluate(() => {
    const f = (window as any).__fileLinks;
    f.link = f.target.querySelector('.workspace-file-link');
    f.current = { projectId: 'beta', sessionId: 'task-two' };
    for (let i = 0; i < 20; i++) f.stream(f.target, f.value + '\n\nMore text ' + i);
  });
  await expect(output).toContainText('More text 19');
  expect(await page.evaluate(() => (window as any).__fileLinks.link === document.querySelector('#file-link-fixture .workspace-file-link'))).toBe(true);
  await output.locator('.workspace-file-link').first().click();
  const result = await page.evaluate(() => ({ calls: (window as any).__fileLinks.calls, clicks: (window as any).__fileLinks.clicks }));
  expect(result.calls).toHaveLength(1);
  expect(result.calls[0].context).toEqual({ projectId: 'alpha', sessionId: 'task-one' });
  expect(result.clicks[0].context).toEqual({ projectId: 'alpha', sessionId: 'task-one' });
  expect(result.clicks[0].file.path).toBe('index.html');
});

test('Markdown local links stay inert until resolution and stale file resolutions cannot relink a reused task', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await page.evaluate(async () => {
    // Vite may keep a timestamped dependency after another test edits the app.
    const source = await (await fetch('/src/dom.ts')).text();
    const files = await import(source.match(/from ["']([^"']*file-links\.ts[^"']*)["']/)![1]); const { markdown } = await import('/src/dom.ts');
    const target = document.createElement('div'); target.id = 'file-link-fixture'; document.body.append(target);
    const f = (window as any).__fileLinks = { target, files, markdown, calls: [] as any[], releases: [] as any[], clicks: [] as any[] };
    files.configureFileLinks({ context: () => ({ projectId: 'alpha', sessionId: 'one' }),
      resolve: (context: any, paths: string[]) => new Promise(resolve => { f.calls.push({ context, paths }); f.releases.push(() => resolve(paths.map(input => ({ input, path: input, previewable: true })))); }),
      open: (context: any, file: any) => { f.clicks.push({ context, file }); },
    });
    await markdown(target, '[Preview](index.html) [Unsafe](file:///etc/passwd) [Traversal](../secret.html) <a data-workspace-file="index.html" href="javascript:alert(1)">Forged</a>');
  });
  const output = page.locator('#file-link-fixture');
  await expect.poll(() => page.evaluate(() => (window as any).__fileLinks.calls.length)).toBe(1);
  await expect(output.locator('a[href^="file:"], a[href="index.html"], [data-workspace-file]')).toHaveCount(0);
  await page.evaluate(async () => {
    const f = (window as any).__fileLinks;
    f.files.bindFileLinkContext(f.target, { projectId: 'beta', sessionId: 'two' });
    await f.markdown(f.target, 'Other thread logo.svg');
    f.releases[0]();
  });
  await expect(output.locator('.workspace-file-link')).toHaveCount(0);
  await expect(output).toHaveText('Other thread logo.svg');
  await expect.poll(() => page.evaluate(() => (window as any).__fileLinks.calls.length)).toBe(2);
  await page.evaluate(() => (window as any).__fileLinks.releases[1]());
  await expect(output.locator('.workspace-file-link')).toHaveCount(1);
  await output.locator('.workspace-file-link').click();
  expect(await page.evaluate(() => (window as any).__fileLinks.clicks[0].context)).toEqual({ projectId: 'beta', sessionId: 'two' });
});

test('identical streamed filenames relink to the newly selected worker context', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await page.evaluate(async () => {
    // Vite may keep a timestamped dependency after another test edits the app.
    const source = await (await fetch('/src/dom.ts')).text();
    const files = await import(source.match(/from ["']([^"']*file-links\.ts[^"']*)["']/)![1]); const { streamMarkdown } = await import('/src/streaming-markdown.ts');
    const target = document.createElement('div'); target.id = 'file-link-fixture'; document.body.append(target);
    const f = (window as any).__fileLinks = { target, files, streamMarkdown, clicks: [] as any[] };
    files.configureFileLinks({ context: () => ({ projectId: 'alpha', sessionId: 'worker-one' }),
      resolve: async (_: any, paths: string[]) => paths.map(input => ({ input, path: input, previewable: true })),
      open: (context: any, file: any) => { f.clicks.push({ context, file }); },
    });
    streamMarkdown(target, 'Open `index.html`.');
  });
  const output = page.locator('#file-link-fixture');
  await expect(output.locator('.workspace-file-link')).toHaveCount(1);
  await page.evaluate(() => {
    const f = (window as any).__fileLinks;
    f.files.bindFileLinkContext(f.target, { projectId: 'alpha', sessionId: 'worker-two' });
    f.streamMarkdown(f.target, 'Open `index.html`.');
  });
  await expect(output.locator('.workspace-file-link')).toHaveCount(1);
  await output.locator('.workspace-file-link').click();
  expect(await page.evaluate(() => (window as any).__fileLinks.clicks[0].context.sessionId)).toBe('worker-two');
});

test('completion refresh links a file that the agent mentioned before creating it', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await page.evaluate(async () => {
    const source = await (await fetch('/src/dom.ts')).text();
    const files = await import(source.match(/from ["']([^"']*file-links\.ts[^"']*)["']/)![1]);
    const { markdown } = await import('/src/dom.ts');
    const target = document.createElement('div'); target.id = 'file-link-fixture'; document.body.append(target);
    const f = (window as any).__fileLinks = { files, target, exists: false, calls: 0, context: { projectId: 'alpha', sessionId: 'one' } };
    files.configureFileLinks({ context: () => f.context,
      resolve: async (_: any, paths: string[]) => { f.calls++; return f.exists ? paths.map(input => ({ input, path: input, previewable: true })) : []; },
      open: () => {},
    });
    await markdown(target, 'I am creating `index.html`.');
  });
  await expect.poll(() => page.evaluate(() => (window as any).__fileLinks.calls)).toBe(1);
  await expect(page.locator('#file-link-fixture .workspace-file-link')).toHaveCount(0);
  await page.evaluate(() => {
    const f = (window as any).__fileLinks; f.exists = true; f.files.refreshFileLinks(f.context);
  });
  await expect(page.locator('#file-link-fixture .workspace-file-link')).toHaveCount(1);
  expect(await page.evaluate(() => (window as any).__fileLinks.calls)).toBe(2);
});

test.describe('streaming scroll regressions', () => {
  test.beforeEach(async ({ page }) => {
    await installControlledStreaming(page);
    await page.goto('/?cards');
    await page.locator('.task-item', { hasText: 'Turn cards' }).click();
    await expect(page.locator('.task-item.selected .task-title')).toHaveText('Turn cards');
  });

  test('long live Markdown keeps its newest blocks mounted and restores the head for reading and Find', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    const id = await startTurn(page, 'conversation', false);
    const blocks = Array.from({ length: 36 }, (_, index) =>
      `Section ${index} unique marker.  \n${'A line in this section.  \n'.repeat(7)}Last line.`);
    const body = blocks.join('\n\n') + '\n\n';
    const tail = 'An **open tail**.';
    const output = live(page), spacer = output.locator(':scope > .stream-head-spacer');
    await push(page, id, body + tail + '\n');
    await expect(output.locator('strong')).toHaveText('open tail');
    await expect(spacer).toHaveAttribute('aria-hidden', 'true');
    await expect(output).toContainText('Section 35 unique marker.');
    await expect(output).not.toContainText('Section 0 unique marker.');
    expect(await output.locator(':scope > p').count()).toBeLessThanOrEqual(13);
    await expect.poll(() => transcript(page).evaluate(node => node.scrollHeight - node.scrollTop - node.clientHeight)).toBeLessThanOrEqual(2);

    const collapsedHeight = await transcript(page).evaluate(node => node.scrollHeight);
    await spacer.evaluate(node => {
      const scroller = node.closest('#transcript')!;
      scroller.scrollTop += node.getBoundingClientRect().bottom - scroller.getBoundingClientRect().top - 30;
    });
    await expect(spacer).toHaveCount(0);
    await expect(output.locator(':scope > p')).toHaveCount(37);
    expect(Math.abs(await transcript(page).evaluate(node => node.scrollHeight) - collapsedHeight)).toBeLessThanOrEqual(1);

    const box = (await transcript(page).boundingBox())!;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    const returnToBottom = async (): Promise<void> => {
      await page.mouse.wheel(0, 100_000);
      await expect.poll(() => page.evaluate(() => (window as any).__scrollFixture.following())).toBe(true);
      await expect.poll(() => transcript(page).evaluate(node => node.scrollHeight - node.scrollTop - node.clientHeight)).toBeLessThanOrEqual(2);
    };
    await returnToBottom();
    await push(page, id, '\nLast live paragraph.\n');
    await expect(spacer).toHaveCount(1);
    await output.evaluate(node => document.getSelection()?.selectAllChildren(node));
    await expect(spacer).toHaveCount(0);
    expect(await page.evaluate(() => document.getSelection()?.toString())).toContain('Section 0 unique marker.');
    await page.evaluate(() => document.getSelection()?.removeAllRanges());
    await returnToBottom();
    await push(page, id, 'One more line.\n');
    await expect(spacer).toHaveCount(1);
    await page.keyboard.press('Control+f');
    const find = page.getByRole('searchbox', { name: 'Find in thread' });
    await find.fill('Section 0 unique marker.');
    await expect(page.locator('.thread-find-count')).toHaveText('1 of 1');
    await expect(spacer).toHaveCount(0);

    await find.press('Escape');
    await returnToBottom();
    const ending = '\nFinal **Markdown** with a literal `tick.\n';
    await push(page, id, ending);
    await expect(spacer).toHaveCount(1);
    await expect.poll(() => transcript(page).evaluate(node => node.scrollHeight - node.scrollTop - node.clientHeight)).toBeLessThanOrEqual(2);
    expect(await page.evaluate(() => (window as any).__scrollFixture.following())).toBe(true);
    await page.evaluate(id => {
      (window as any).__streamHoldMessages = id;
      (window as any).__streamFixtures[id].done();
    }, id);
    await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseStreamMessages)).toBe('function');
    await expect(spacer).toHaveCount(0);
    await expect(output.locator(':scope > p')).toHaveCount(39);
    await expect(output.locator(':scope > p').last()).toHaveText('Final Markdown with a literal `tick.');
    await page.evaluate(() => { (window as any).__streamHoldMessages = null; (window as any).__releaseStreamMessages(); });
    await expect(output).toHaveCount(0);
    const saved = transcript(page).locator('.turn-card-reply [data-markdown]').last();
    await expect(saved.locator(':scope > p')).toHaveCount(39);
    const expected = await page.evaluate(async source => (await import('/src/dom.ts')).markdownHtml(source, false),
      body + tail + '\n\nLast live paragraph.\nOne more line.\n' + ending);
    expect(await saved.innerHTML()).toBe(expected);
  });

  test('streaming Markdown caps a burst and cancels queued commits when its reply detaches', async ({ page }) => {
    const observed = await page.evaluate(async () => {
      const { markdownHtml } = await import('/src/dom.ts');
      const { streamMarkdown } = await import('/src/streaming-markdown.ts');
      const value = Array.from({ length: 40 }, (_, i) => `Paragraph ${i}.\n\n`).join('') + '**Latest tail**\n';
      await markdownHtml('Warm the Markdown renderer.', false);
      const scroller = document.body.appendChild(document.createElement('div'));
      scroller.innerHTML = '<div class="turn-card is-live"><div class="turn-card-reply is-live"><div class="live-text"></div></div></div>';
      const output = scroller.querySelector<HTMLElement>('.live-text')!;
      let firstCommit = 0, lateWrites = 0;
      const lateObserver = new MutationObserver(late => { lateWrites += late.length; });
      await new Promise<void>(resolve => {
        const observer = new MutationObserver(records => {
          if (!output.querySelector('strong')) return;
          firstCommit = output.querySelectorAll('p').length;
          observer.disconnect();
          lateObserver.observe(output, { subtree: true, childList: true, characterData: true });
          scroller.remove();
          // Reattach after the disconnect is observed. Old timers could otherwise wake onto a connected node.
          queueMicrotask(() => { document.body.append(scroller); resolve(); });
        });
        observer.observe(output, { childList: true });
        streamMarkdown(output, value, scroller);
      });
      for (let i = 0; i < 8; i++) await new Promise(requestAnimationFrame);
      lateObserver.disconnect();
      scroller.remove();
      return { firstCommit, lateWrites };
    });
    expect(observed.firstCommit).toBeGreaterThan(0);
    expect(observed.firstCommit).toBeLessThanOrEqual(4);
    expect(observed.lateWrites).toBe(0);
  });

  test('streaming Markdown commits in its caller’s slot and caps blocks per frame during typing', async ({ page }) => {
    await page.clock.install();
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1000));
    const output = page.locator('#typing-stream-fixture');
    const source = 'One.\n\nTwo.\n\nThree.\n\nFour.\n\nFive.\n\n## Open tail\n';
    await page.evaluate(async source => {
      const { markdownHtml } = await import('/src/dom.ts');
      const { streamMarkdown } = await import('/src/streaming-markdown.ts');
      const { scheduleStreamWork, typingRecently } = await import('/src/stream-priority.ts');
      await markdownHtml('Warm the Markdown renderer.', false);
      const target = document.body.appendChild(document.createElement('div'));
      target.id = 'typing-stream-fixture';
      const commits: { blocks: number; frame: number; typing: boolean }[] = [];
      let frame = 0;
      const countFrame = () => {
        frame++;
        if (target.querySelectorAll('p').length < 5) requestAnimationFrame(countFrame);
      };
      requestAnimationFrame(countFrame);
      const observer = new MutationObserver(() => {
        const blocks = target.querySelectorAll('p').length;
        if (!blocks || commits.at(-1)?.blocks === blocks) return;
        commits.push({ blocks, frame, typing: typingRecently() });
        target.dataset.commits = JSON.stringify(commits);
        if (blocks === 5) observer.disconnect();
      });
      observer.observe(target, { childList: true });
      document.querySelector('#prompt')!.dispatchEvent(new InputEvent('input', { bubbles: true }));
      scheduleStreamWork(target, () => {
        target.dataset.slotFrame = String(frame);
        streamMarkdown(target, source);
      });
    }, source);
    await page.clock.runFor(90);
    expect(await output.locator('h2').textContent()).toBe('Open tail');
    const midCount = await output.locator('p').count();
    expect(midCount).toBeGreaterThanOrEqual(1);
    expect(midCount).toBeLessThan(5);
    const firstFrame = Number(await output.getAttribute('data-slot-frame'));
    expect(firstFrame).toBeGreaterThanOrEqual(1);
    await output.evaluate(async (target, text) => {
      const { streamMarkdown } = await import('/src/streaming-markdown.ts');
      const { scheduleStreamWork } = await import('/src/stream-priority.ts');
      document.querySelector('#prompt')!.dispatchEvent(new InputEvent('input', { bubbles: true }));
      scheduleStreamWork(target, () => streamMarkdown(target as HTMLElement, text));
    }, source.replace('Open tail', 'Updated tail'));
    await page.clock.runFor(160);
    expect(await output.locator('h2').textContent()).toBe('Updated tail');
    await page.clock.runFor(120);
    const commits: { blocks: number; frame: number; typing: boolean }[] = JSON.parse(await output.getAttribute('data-commits') ?? '[]');
    expect(commits.map(({ blocks }) => blocks)).toEqual([1, 2, 3, 4, 5]);
    expect(commits[0].frame).toBe(firstFrame);
    for (let i = 1; i < commits.length; i++) expect(commits[i].frame).toBeGreaterThan(commits[i - 1].frame);
    expect(commits.every(({ typing }) => typing)).toBe(true);
    await expect(output.locator('p')).toHaveText(['One.', 'Two.', 'Three.', 'Four.', 'Five.']);
  });

  test('a live code block uses a scroller after typing pauses and its lines overflow', async ({ page }) => {
    await page.clock.install();
    const id = await startTurn(page, 'conversation', false);
    const pre = live(page).locator('pre');
    await push(page, id, '```txt\nshort\n');
    await expect(pre).toHaveCSS('overflow-x', 'clip');
    await expect(pre).not.toHaveAttribute('tabindex', '0');
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
    await prompt(page).press('a');
    await push(page, id, 'wide_'.repeat(400) + '\n');
    await page.clock.runFor(399);
    await expect(pre).toContainText('wide_'.repeat(400));
    await expect(pre).not.toHaveAttribute('tabindex', '0');
    await page.clock.runFor(120);
    await expect(pre).toHaveCSS('overflow-x', 'auto');
    await expect(pre).toHaveAttribute('tabindex', '0');
    await page.clock.resume();
    await finish(page, id);
  });

  test('streaming Markdown collapses its offscreen head after typing pauses without another delta', async ({ page }) => {
    await page.clock.install();
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 1000));
    const output = page.locator('#collapse-stream-fixture .live-text');
    await page.evaluate(async () => {
      const { markdownHtml } = await import('/src/dom.ts');
      const { streamMarkdown } = await import('/src/streaming-markdown.ts');
      const { followTranscriptBottom } = await import('/src/transcript-scroll.ts');
      await markdownHtml('Warm the Markdown renderer.', false);
      const scroller = document.body.appendChild(document.createElement('div'));
      scroller.id = 'collapse-stream-fixture';
      scroller.style.cssText = 'position: fixed; top: 0; height: 200px; width: 500px; overflow: auto;';
      scroller.innerHTML = '<div class="turn-card is-live"><div class="turn-card-reply is-live"><div class="live-text"></div></div></div>';
      const target = scroller.querySelector<HTMLElement>('.live-text')!;
      followTranscriptBottom(scroller, () => true);
      new ResizeObserver(() => { scroller.scrollTop = scroller.scrollHeight; }).observe(target);
      document.querySelector('#prompt')!.dispatchEvent(new InputEvent('beforeinput', { bubbles: true, inputType: 'insertText' }));
      const blocks = Array.from({ length: 5 }, (_, i) => `Section ${i}.  \n${'A line.  \n'.repeat(32)}Last line.\n\n`);
      streamMarkdown(target, blocks.join('') + '## Open tail\n', scroller);
    });
    await page.clock.runFor(90);
    for (let i = 0; i < 4; i++) {
      await page.evaluate(() => {
        document.querySelector('#prompt')!.dispatchEvent(new InputEvent('beforeinput', { bubbles: true, inputType: 'insertText' }));
      });
      await page.clock.runFor(220);
    }
    await expect(output.locator('p')).toHaveCount(5);
    const spacer = output.locator('.stream-head-spacer');
    await expect(spacer).toHaveCount(0);
    await page.clock.runFor(280);
    await expect(spacer).toHaveCount(1);
    await expect(output.locator('h2')).toHaveText('Open tail');
  });

  for (const reducedMotion of ['no-preference', 'reduce'] as const) {
    test(`final tool-only handoff keeps the reply at the reading line (${reducedMotion})`, async ({ page }) => {
      await page.emulateMedia({ reducedMotion });
      await prompt(page).fill('Controlled streaming response');
      await prompt(page).press('Enter');
      await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
      const id = await page.evaluate(() => (window as any).__latestStreamId);
      await page.evaluate(id => {
        const fixture = (window as any).__streamFixtures[id];
        for (let i = 0; i < 20; i++) fixture.tool();
      }, id);
      await expect(page.locator('#stream-region .tool-activity')).toHaveCount(20);
      await expect.poll(() => page.evaluate(() => {
        const scroller = document.querySelector('#transcript')!;
        return document.querySelector('#stream-region .turn-card')!.getBoundingClientRect().top < scroller.getBoundingClientRect().top;
      })).toBe(true);
      // One task: the handoff, rather than the reply's delayed timer, must fold the trace.
      await page.evaluate(id => {
        const fixture = (window as any).__streamFixtures[id];
        fixture.push('All done. This is the final answer.'); fixture.done();
      }, id);
      await expect(page.locator('#stream-region .turn-card')).toHaveCount(0);
      const reply = transcript(page).locator('.turn-card').last().locator('.turn-card-reply');
      await expect(reply).toContainText('All done. This is the final answer.');
      await expect.poll(() => reply.evaluate(node => {
        const scroller = document.querySelector('#transcript')!, bounds = scroller.getBoundingClientRect();
        const line = bounds.top + (parseFloat(getComputedStyle(scroller).scrollPaddingTop) || 0), box = node.getBoundingClientRect();
        return box.top >= line - 1 && box.bottom <= bounds.bottom + 1;
      })).toBe(true);
    });
  }

  test('paces streaming Markdown between keystrokes and renders every delta after typing stops', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    const id = await startTurn(page, 'conversation', false);
    const output = live(page), field = prompt(page);
    await push(page, id, '**Starting the reply.**');
    await expect(output.locator('strong')).toHaveText('Starting the reply.');
    await field.focus();
    await page.clock.install();
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 100));
    await output.evaluate((node, id) => {
      const fixture = (window as any).__streamFixtures[id];
      let visibleText = node.textContent;
      const observer = new MutationObserver(() => {
        if (visibleText === node.textContent) return;
        visibleText = node.textContent;
        const count = Number(node.getAttribute('data-stream-paints') ?? 0);
        node.setAttribute('data-stream-paints', String(count + 1));
      });
      observer.observe(node, { subtree: true, childList: true, characterData: true });
      let delta = 0;
      const timer = setInterval(() => fixture.push(` part ${++delta}.`), 16);
      (window as any).__stopPacingStream = () => {
        clearInterval(timer);
        observer.disconnect();
        fixture.push(' **All done.**');
        return delta;
      };
    }, id);

    const paintCount = async () => Number(await output.getAttribute('data-stream-paints'));
    for (let i = 0; i < 5; i++) {
      const before = await paintCount();
      await field.press('a');
      await page.clock.runFor(19);
      expect(await paintCount()).toBe(before);
      await page.clock.runFor(231);
      expect(await paintCount()).toBeGreaterThan(before + 1);
    }
    await expect(field).toHaveValue('aaaaa');
    await expect(field).toBeFocused();
    const parts: number = await page.evaluate(() => (window as any).__stopPacingStream());

    // Let the typing session expire with the reply still live.
    await page.clock.runFor(600);
    const expected = 'Starting the reply.' + Array.from({ length: parts }, (_, i) => ` part ${i + 1}.`).join('') + ' All done.';
    await expect(output.locator('strong')).toHaveText(['Starting the reply.', 'All done.']);
    await expect(output.locator(':scope > p')).toHaveText(expected);
    await page.clock.resume();
    await finish(page, id);
    await expect(transcript(page).locator('.agent-message .message-content').last()).toHaveText(expected);
  });

  test('typing during long streaming avoids mention measurements and composer mutation follows', async ({ page }) => {
    const id = await startTurn(page, 'conversation', false);
    // A complete line after the marker establishes its block boundary, so its arrival means the backlog drained.
    await push(page, id, 'A long streaming paragraph.\n\n'.repeat(99) + 'The newest settled paragraph.\n\nThe open tail.\n');
    await expect(live(page).locator(':scope > p').filter({ hasText: 'The newest settled paragraph.' })).toBeVisible();
    await prompt(page).focus();
    await page.waitForTimeout(400);
    await prompt(page).evaluate(node => {
      const input = node as HTMLTextAreaElement, rects = input.getClientRects.bind(input);
      (window as any).__mentionReads = 0;
      input.getClientRects = () => { (window as any).__mentionReads++; return rects(); };
      const height = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollHeight')!.get!;
      (window as any).__promptReads = 0;
      Object.defineProperty(input, 'scrollHeight', { configurable: true, get() { (window as any).__promptReads++; return height.call(input); } });
    });
    await page.evaluate(id => {
      (window as any).__typingStream = setInterval(() => (window as any).__streamFixtures[id].push('More streamed words. '), 25);
    }, id);
    const draft = 'A draft while the answer streams';
    await prompt(page).pressSequentially(draft, { delay: 5 });
    await page.evaluate(() => clearInterval((window as any).__typingStream));
    expect(await page.evaluate(() => (window as any).__mentionReads)).toBe(0);
    // One line of plain text is measured off-layout (main.ts fitTyped): typing it reads no prompt layout at all.
    expect(await page.evaluate(() => (window as any).__promptReads)).toBe(0);
    await page.waitForTimeout(200);
    const calls = await page.evaluate(async () => {
      const input = document.querySelector('#prompt')!;
      (window as any).__followCalls = 0;
      input.setAttribute('aria-description', 'Draft');
      input.setAttribute('data-fixture', 'changed');
      (input as HTMLElement).style.setProperty('--fixture', '1');
      input.append(document.createComment('composer mutation'));
      await new Promise(resolve => setTimeout(resolve, 0));
      return (window as any).__followCalls;
    });
    expect(calls).toBe(0);
    await push(page, id, '\n\nAnother live line.');
    await expect.poll(() => transcript(page).evaluate(node => node.scrollHeight - node.scrollTop - node.clientHeight)).toBeLessThanOrEqual(2);
    await page.setViewportSize({ width: 1180, height: 780 });
    await prompt(page).fill('A growing draft\n'.repeat(20));
    await expect.poll(() => transcript(page).evaluate(node => node.scrollHeight - node.scrollTop - node.clientHeight)).toBeLessThanOrEqual(2);
    await prompt(page).fill('Short again');
    await expect.poll(() => transcript(page).evaluate(node => node.scrollHeight - node.scrollTop - node.clientHeight)).toBeLessThanOrEqual(2);
    // The viewport's delayed resize restoration must finish before the reader scrolls.
    await expect(transcript(page)).not.toHaveAttribute('data-window-resizing');
    await expect.poll(() => transcript(page).evaluate(node => node.scrollHeight - node.scrollTop - node.clientHeight)).toBeLessThanOrEqual(2);
    await transcript(page).hover();
    const wheelTarget = await transcript(page).evaluate(node =>
      Math.max(0, Math.min(node.scrollTop - 350, node.scrollHeight - node.clientHeight)));
    await page.mouse.wheel(0, -350);
    await expect.poll(() => page.evaluate(() => (window as any).__scrollFixture.following())).toBe(false);
    // Wheel delivery releases follow synchronously, but Chrome applies its scroll asynchronously.
    // Require the whole reachable displacement and three stable frames before saving the baseline.
    await expect.poll(() => transcript(page).evaluate(async (node, target) => {
      const tops: number[] = [];
      for (let frame = 0; frame < 3; frame++) {
        await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
        tops.push(node.scrollTop);
      }
      return tops.every(top => Math.abs(top - target) <= 1 && top === tops[0]);
    }, wheelTarget)).toBe(true);
    const top = await transcript(page).evaluate(node => node.scrollTop);
    const shrinkReads = await page.evaluate(() => {
      const card = document.querySelector<HTMLElement>('#stream-region .turn-card')!, rect = card.getBoundingClientRect.bind(card);
      let reads = 0;
      card.getBoundingClientRect = () => { reads++; return rect(); };
      try { (window as any).__scrollFixture.follow(); return reads; }
      finally { card.getBoundingClientRect = rect; }
    });
    expect(shrinkReads).toBe(0);
    await push(page, id, '\n\nNew output while reading above.\n\n'.repeat(10));
    const afterPush = await transcript(page).evaluate(node => node.scrollTop);
    await prompt(page).pressSequentially(' and keep typing');
    await expect(live(page)).toContainText('New output while reading above.');
    const afterTyping = await transcript(page).evaluate(node => node.scrollTop);
    expect({ afterPush, afterTyping }).toEqual({ afterPush: top, afterTyping: top });
    await page.setViewportSize({ width: 1100, height: 820 });
    await page.waitForTimeout(250);
    expect(await page.evaluate(() => (window as any).__scrollFixture.following())).toBe(false);
    const reading = await live(page).locator('p').evaluateAll(nodes => {
      const scroller = document.querySelector('#transcript')!, line = scroller.getBoundingClientRect().top + parseFloat(getComputedStyle(scroller).scrollPaddingTop);
      const index = nodes.findIndex(node => node.getBoundingClientRect().bottom > line);
      return { index, top: nodes[index].getBoundingClientRect().top };
    });
    await finish(page, id);
    const savedLine = transcript(page).locator('.turn-card').last().locator('.message-content p').nth(reading.index);
    expect(Math.abs((await savedLine.boundingBox())!.y - reading.top)).toBeLessThanOrEqual(1);
    expect(await page.evaluate(() => (window as any).__scrollFixture.following())).toBe(false);
  });

  test('fractional follow terminates stalled steps without counting normal motion as stuck', async ({ page }) => {
    const result = await page.evaluate(() => {
      const scroller = document.querySelector('#transcript')!, fixture = (window as any).__scrollFixture;
      const raf = window.requestAnimationFrame;
      const run = (round: boolean) => {
        fixture.reset();
        let top = 497, queued = false;
        Object.defineProperties(scroller, {
          scrollHeight: { configurable: true, get: () => 1000.75 },
          clientHeight: { configurable: true, get: () => 500 },
          scrollTop: { configurable: true, get: () => top, set: value => { top = Math.min(500.75, round ? Math.floor(value) : value); } },
        });
        window.requestAnimationFrame = () => { queued = true; return 1; };
        const steps = [];
        for (let frame = 1; frame <= 12; frame++) {
          queued = false; fixture.spring(frame * 8); steps.push(top);
          if (!queued) break;
        }
        return { steps, queued, gap: 500.75 - top };
      };
      try { return { moving: run(false), rounded: run(true) }; }
      finally {
        window.requestAnimationFrame = raf;
        for (const key of ['scrollHeight', 'clientHeight', 'scrollTop']) delete (scroller as any)[key];
      }
    });
    expect(result.moving.steps[2]).toBeLessThan(500);
    expect(result.moving.steps[2]).toBeGreaterThan(result.moving.steps[1]);
    expect(result.rounded.queued).toBe(false);
    expect(result.rounded.steps.length).toBeLessThanOrEqual(4);
    expect(result.rounded.gap).toBeLessThanOrEqual(0.5);
  });

  test('streaming prompt overflow matches its client box across interface sizes and imported themes', async ({ page }) => {
    const results = await page.evaluate(async () => {
      const sizingUrl = '/src/ui-size.ts', paletteUrl = '/src/palette.ts';
      const { setUiScale } = await import(sizingUrl), { palette } = await import(paletteUrl);
      const input = document.querySelector<HTMLTextAreaElement>('#prompt')!, results = [];
      for (const imported of [false, true]) {
        palette.setVsix(imported ? { id: 'scroll-fixture', name: 'Fixture', extension: 'fixture.theme', kind: 'dark', colors: {} } : null);
        for (const scale of [.8, 1, 1.6]) {
          setUiScale(scale);
          for (const lines of [1, 4, 20, 1]) {
            input.value = 'A line of the draft\n'.repeat(lines);
            input.dispatchEvent(new Event('input', { bubbles: true }));
            const style = getComputedStyle(input);
            results.push({ box: style.boxSizing, borders: parseFloat(style.borderTopWidth) + parseFloat(style.borderBottomWidth),
              correct: input.style.overflowY === (input.scrollHeight > input.clientHeight + 1 ? 'auto' : 'hidden') });
          }
        }
      }
      return results;
    });
    expect(results.every(result => result.box === 'border-box' && result.borders === 0 && result.correct)).toBe(true);
  });

  test('thread switching resets follow and Read more still pauses it', async ({ page }) => {
    const id = await startTurn(page, 'conversation', false);
    await push(page, id, 'Long reply for reading.\n\n'.repeat(60));
    await finish(page, id);
    const more = transcript(page).locator('.turn-card-more').last();
    const paused = await more.evaluate(node => {
      (node as HTMLElement).click();
      // A scroll notification from the preceding pin can arrive after this click.
      document.querySelector('#transcript')!.dispatchEvent(new Event('scroll'));
      return !(window as any).__scrollFixture.following();
    });
    expect(paused).toBe(true);
    await expect(more).toHaveText('Read more');
    await more.click();
    await expect(more).toHaveText('Show less');
    expect(await page.evaluate(() => (window as any).__scrollFixture.following())).toBe(false);
    await expect.poll(() => more.evaluate(node => {
      const reply = node.closest('.turn-card-reply')!, scroller = document.querySelector('#transcript')!;
      return [...reply.getAnimations({ subtree: true }), ...scroller.getAnimations()].some(animation => animation.playState === 'running');
    })).toBe(false);
    await transcript(page).evaluate(node => { node.scrollTop = node.scrollHeight; node.dispatchEvent(new Event('scroll')); });
    expect(await page.evaluate(() => (window as any).__scrollFixture.following())).toBe(false);
    await transcript(page).hover();
    await page.mouse.wheel(0, 1);
    await expect.poll(() => page.evaluate(() => (window as any).__scrollFixture.following())).toBe(true);
    const top = await transcript(page).evaluate(node => node.scrollTop);
    await page.mouse.wheel(0, -200);
    await expect.poll(() => transcript(page).evaluate(node => node.scrollTop)).toBeLessThan(top);
    await page.mouse.wheel(0, 100000);
    await expect.poll(() => page.evaluate(() => (window as any).__scrollFixture.following())).toBe(true);
    await page.locator('.task-item', { hasText: 'Turn cards' }).click();
    await expect.poll(() => page.evaluate(() => (window as any).__scrollFixture.following())).toBe(true);
    await page.locator('.task-item', { hasText: 'Controlled streaming response' }).click();
    await expect.poll(() => page.evaluate(() => (window as any).__scrollFixture.following())).toBe(true);
    await expect.poll(() => transcript(page).evaluate(node => node.scrollHeight - node.scrollTop - node.clientHeight)).toBeLessThanOrEqual(2);
  });
});
