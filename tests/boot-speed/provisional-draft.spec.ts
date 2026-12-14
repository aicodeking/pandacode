import { expect, test } from '@playwright/test';
import { PROVIDERS_DELAY, type SavedHarness, type BootWindow, slowProviders, answered, paintedBeforeProviders, release, sent, sentHarnesses, heldCorrection } from './helpers';

test('a New task drafted from the last launch\'s list is corrected when the real list lands during its creation', async ({ page }) => {
  test.setTimeout(45_000);
  // The last launch knew only a harness the real list reports as missing.
  await slowProviders(page, [{ id: 'antigravity', name: 'Antigravity', installed: true, models: [] }], true);
  await page.goto('/');
  await paintedBeforeProviders(page);
  await page.evaluate(() => { (window as BootWindow).__holdDraft = true; });
  // Past the wait for the real list, a New task uses the last launch's list (provisional).
  await page.waitForTimeout(PROVIDERS_DELAY + 300);
  await page.locator('.sidebar-actions .new-task-button').click();
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseDraft), { timeout: 10_000, message: 'create_session is out' }).toBe('function');
  // The real list lands while create_session is awaited; then the draft is created.
  await release(page);
  await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();
  await page.evaluate(() => (window as BootWindow).__releaseDraft!());
  await expect(page.locator('.new-task-welcome')).toBeVisible({ timeout: 10_000 });
  // ⌘N's placeholder draws first; the created draft takes its place once create_session answers.
  await expect(page.locator('#prompt')).not.toHaveAttribute('data-session-id', /^pending-draft:/, { timeout: 10_000 });
  const draft = await page.locator('#prompt').getAttribute('data-session-id');
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__configured ?? []), { timeout: 10_000, message: 'the draft moved to an installed harness' })
    .toEqual([{ sessionId: draft, provider: 'claude' }]);
});

test('early New chat waits for the first session snapshot and keeps its typed text', async ({ page }) => {
  test.setTimeout(45_000);
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    let body = await response.text();
    body = body.replace(/case ["']list_sessions["']\s*:/, '$& if (!window.__bootSnapshotAsked) { window.__bootSnapshotAsked = true; await new Promise(resolve => { window.__releaseBootSnapshot = resolve; }); }');
    body = body.replace(/case ["']chat_create["']\s*:\s*\{/, '$& window.__earlyChats = (window.__earlyChats ?? 0) + 1;');
    await route.fulfill({ response, body });
  });
  await page.goto('/');
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseBootSnapshot), { timeout: 15_000 }).toBe('function');
  const button = page.locator('.sidebar-actions .new-chat-button');
  await button.click();
  // No chat may open against a snapshot that boot has yet to apply.
  await page.waitForTimeout(500);
  expect(await page.evaluate(() => (window as any).__earlyChats ?? 0)).toBe(0);
  await expect(button).toHaveAttribute('aria-busy', 'true');
  await page.evaluate(() => (window as any).__releaseBootSnapshot());
  await expect.poll(() => page.evaluate(() => (window as any).__earlyChats ?? 0)).toBe(1);
  await expect(button).not.toHaveAttribute('aria-busy', 'true');
  const prompt = page.locator('#prompt');
  const chat = await prompt.getAttribute('data-session-id');
  expect(chat).toBeTruthy();
  expect(chat).not.toBe('session-1');
  await prompt.fill('Keep this early chat draft');
  await page.waitForTimeout(500);
  await expect(prompt).toHaveAttribute('data-session-id', chat!);
  await expect(prompt).toHaveValue('Keep this early chat draft');
});

for (const earlyChat of [true, false]) {
  test(earlyChat ? 'early New chat stays in front of the remembered project draft' : 'startup reopens the remembered project draft without a creation press', async ({ page }) => {
    test.setTimeout(45_000);
    const text = 'Keep this remembered project draft';
    type RestoreWindow = Window & { __releaseBootSnapshot?: () => void; __startupChatId?: string };
    await page.addInitScript(draft => {
      localStorage.setItem('pandacode.project', 'project-1');
      localStorage.setItem('pandacode.openThread', 'unsent-project-draft');
      localStorage.setItem('pandacode.openNewTask', '1');
      localStorage.setItem('pandacode.draft:new:project-1', JSON.stringify({ t: Date.now(), text: draft }));
    }, text);
    await page.route('**/src/preview.ts*', async route => {
      const response = await route.fetch();
      const body = (await response.text())
        .replace(/case ["']list_sessions["']\s*:/, '$& if (!window.__releaseBootSnapshot) await new Promise(resolve => { window.__releaseBootSnapshot = resolve; });')
        .replace(/(case ["']chat_create["']\s*:\s*\{[\s\S]*?)(emit\(["']sessions-changed["'])/, '$1 window.__startupChatId = result.id; $2');
      await route.fulfill({ response, body });
    });
    await page.goto('/');
    await expect.poll(() => page.evaluate(() => typeof (window as RestoreWindow).__releaseBootSnapshot), { timeout: 15_000 }).toBe('function');
    const chatButton = page.locator('.sidebar-actions .new-chat-button');
    const taskButton = page.locator('.sidebar-actions .new-task-button');
    if (earlyChat) {
      await chatButton.click();
      await expect(chatButton).toHaveAttribute('aria-busy', 'true');
    }
    await page.evaluate(() => (window as RestoreWindow).__releaseBootSnapshot!());
    const prompt = page.locator('#prompt');
    if (earlyChat) {
      const chatId = () => page.evaluate(() => (window as RestoreWindow).__startupChatId);
      await expect.poll(chatId).toBeTruthy();
      await expect(chatButton).not.toHaveAttribute('aria-busy', 'true');
      await expect(taskButton).not.toHaveAttribute('aria-busy', 'true');
      await expect(prompt).toHaveAttribute('data-session-id', (await chatId())!);
      await expect(prompt).toHaveValue('');
      await expect.poll(() => page.evaluate(() => JSON.parse(localStorage.getItem('pandacode.draft:new:project-1') ?? '{}').text)).toBe(text);
      await page.locator('#navigation .task-item[data-id="session-1"]').click();
      await taskButton.click();
    }
    await expect(page.locator('.new-task-welcome')).toBeVisible();
    await expect(prompt).toHaveValue(text);
  });
}

for (const outcome of ['success', 'failure', 'switch'] as const) {
  test(`Send waits for the explicit harness save after correction: ${outcome}`, async ({ page }) => {
    test.setTimeout(45_000);
    const draft = await heldCorrection(page);
    await page.evaluate(fail => { const w = window as BootWindow; w.__holdExplicit = true; w.__failExplicit = fail; }, outcome === 'failure');
    const menu = page.locator('.model-menu');
    await menu.locator('[role="tab"][data-view="h:codex"]').click();
    await menu.locator('[role="option"]:not([disabled])').first().click();
    const text = 'Send only after Codex is saved';
    await page.locator('#prompt').fill(text);
    await page.locator('#prompt').press('Enter');
    await page.locator('#prompt').press('Enter');
    await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
    await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseExplicit)).toBe('function');
    await page.waitForTimeout(250);
    expect(await sent(page)).toEqual([]);
    await expect(page.locator('#prompt')).toHaveValue(text);
    if (outcome === 'switch') {
      await page.locator('#navigation').getByRole('button', { name: /^pandacode .*Explore the project/ }).click();
      await expect(page.locator('#prompt')).not.toHaveAttribute('data-session-id', draft);
    }
    await page.evaluate(() => (window as BootWindow).__releaseExplicit!());
    if (outcome === 'success') {
      await expect.poll(async () => (await sent(page)).length).toBe(1);
      expect((await sent(page))[0]).toEqual({ sessionId: draft, text });
      const saved = await page.evaluate(async id => (await (await import('/src/preview.ts')).invoke('get_task', { sessionId: id }) as { provider: string }).provider, draft);
      expect(saved).toBe('codex');
    } else {
      if (outcome === 'failure') await expect(menu.getByRole('alert')).toHaveText('Explicit save failed');
      else await page.waitForTimeout(500);
      expect(await sent(page)).toEqual([]);
      if (outcome === 'switch') {
        // Drafts are omitted from the sidebar; New task in their project reopens them.
        const original = await page.evaluate(async id => {
          const preview = await import('/src/preview.ts');
          const task = await preview.invoke('get_task', { sessionId: id }) as { projectId: string };
          const tasks = await preview.invoke('list_sessions', {}) as { id: string; projectId: string; draft: boolean }[];
          return tasks.find(item => item.projectId === task.projectId && !item.draft)!.id;
        }, draft);
        await page.locator(`#navigation .task-item[data-id="${original}"]`).click();
        await page.locator('.sidebar-actions .new-task-button').click();
        await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', draft);
      }
      await expect(page.locator('#prompt')).toHaveValue(text);
      if (outcome === 'failure') {
        const trigger = page.locator('#model-picker-trigger');
        await expect(trigger.locator('[data-logo]')).toHaveAttribute('data-logo', 'claude');
        await expect(trigger.locator('[data-model-label]')).toHaveText('Claude Sonnet 5');
        await menu.locator('[role="tab"][data-view="h:claude"]').click();
        await expect(menu.locator('[role="option"][aria-current="true"]')).toHaveAttribute('data-model', 'sonnet');
        const saved = await page.evaluate(async id => {
          const { provider, model } = await (await import('/src/preview.ts')).invoke('get_task', { sessionId: id }) as SavedHarness;
          return { provider, model };
        }, draft);
        expect(saved).toEqual({ provider: 'claude', model: 'sonnet' });
        await page.keyboard.press('Escape');
        await page.locator('#prompt').press('Enter');
        await expect.poll(() => sent(page)).toEqual([{ sessionId: draft, text }]);
        expect(await sentHarnesses(page)).toEqual([saved]);
      }
    }
  });
}

test('moving a provisional draft to No project preserves provisional tracking and auto-corrects', async ({ page }) => {
  test.setTimeout(60_000);
  await slowProviders(page, [{ id: 'antigravity', name: 'Antigravity', installed: true, models: [] }], true);
  await page.goto('/');
  await paintedBeforeProviders(page, 25_000);
  await page.waitForTimeout(PROVIDERS_DELAY + 300);
  await page.locator('.sidebar-actions .new-task-button').click();
  await expect(page.locator('.new-task-welcome')).toBeVisible({ timeout: 10_000 });
  const prompt = page.locator('#prompt');
  const draft = (await prompt.getAttribute('data-session-id'))!;
  const trigger = page.locator('#model-picker-trigger');
  await expect(trigger.locator('[data-logo]')).toHaveAttribute('data-logo', 'antigravity');

  const text = 'Move this provisional draft to a projectless chat';
  await prompt.fill(text);
  await page.locator('#welcome-project').click();
  await page.getByRole('option', { name: /No project/ }).click();
  await expect(page.getByRole('heading', { name: 'What’s on your mind?' })).toBeVisible({ timeout: 10_000 });
  const chatId = (await prompt.getAttribute('data-session-id'))!;
  expect(chatId).not.toBe(draft);
  await expect(prompt).toHaveValue(text);
  expect(await answered(page), 'still waiting for list_providers').toBeNull();
  await expect(trigger.locator('[data-logo]')).toHaveAttribute('data-logo', 'antigravity');

  await release(page);
  await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();
  await expect(trigger.locator('[data-logo]')).toHaveAttribute('data-logo', 'claude');
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__configured ?? [])).toEqual([{ sessionId: chatId, provider: 'claude' }]);
  const saved = await page.evaluate(async id => {
    const task = await (await import('/src/preview.ts')).invoke('get_task', { sessionId: id }) as SavedHarness;
    return { provider: task.provider, model: task.model };
  }, chatId);
  expect(saved).toEqual({ provider: 'claude', model: 'sonnet' });

  await prompt.press('Enter');
  await expect.poll(() => sent(page)).toEqual([{ sessionId: chatId, text }]);
  expect(await sentHarnesses(page)).toEqual([{ provider: 'claude', model: 'sonnet' }]);
});

test('moving a provisional draft to No project during an in-flight correction discards the empty project draft', async ({ page }) => {
  test.setTimeout(60_000);
  await slowProviders(page, [{ id: 'antigravity', name: 'Antigravity', installed: true, models: [] }], true);
  await page.goto('/');
  await paintedBeforeProviders(page, 25_000);
  await page.waitForTimeout(PROVIDERS_DELAY + 300);
  await page.locator('.sidebar-actions .new-task-button').click();
  await expect(page.locator('.new-task-welcome')).toBeVisible({ timeout: 10_000 });
  const prompt = page.locator('#prompt');
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  const draft = (await prompt.getAttribute('data-session-id'))!;
  const text = 'Move while provisional correction is in flight';
  await prompt.fill(text);

  // Open the project picker before the correction starts, then hold configure_session in flight.
  await page.locator('#welcome-project').click();
  const noProject = page.getByRole('option', { name: /No project/ });
  await expect(noProject).toBeVisible({ timeout: 10_000 });
  await page.evaluate(() => { (window as BootWindow).__holdConfigure = true; });
  await release(page);
  await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseConfigure), { timeout: 10_000 }).toBe('function');

  await noProject.click();
  await page.waitForTimeout(200);
  await expect(prompt).toHaveAttribute('data-session-id', draft);

  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect(page.getByRole('heading', { name: 'What’s on your mind?' })).toBeVisible({ timeout: 10_000 });
  const chatId = (await prompt.getAttribute('data-session-id'))!;
  expect(chatId).not.toBe(draft);
  await expect(prompt).toHaveValue(text);
  await expect(page.locator('#model-picker-trigger [data-logo]')).toHaveAttribute('data-logo', 'claude');

  const sessions = await page.evaluate(async () => {
    const preview = await import('/src/preview.ts');
    return await preview.invoke('list_sessions', {}) as { id: string; provider: string; model: string; draft: boolean }[];
  });
  expect(sessions.find(item => item.id === draft)).toBeUndefined();
  expect(sessions.filter(item => item.draft)).toEqual([]);
  const chat = sessions.find(item => item.id === chatId);
  expect(chat).toMatchObject({ provider: 'claude', model: 'sonnet' });
});

test('leaving an untouched provisional draft during in-flight correction discards it cleanly and honors updated defaults', async ({ page }) => {
  test.setTimeout(60_000);
  const draft = await heldCorrection(page, { openPicker: false });
  const prompt = page.locator('#prompt');
  await expect(prompt).toHaveAttribute('data-session-id', draft);
  await expect(prompt).toHaveValue('');

  // Leave the untouched provisional draft while configure_session is still in flight.
  await page.locator('#navigation .task-item[data-id="session-1"]').click();
  await expect(prompt).toHaveAttribute('data-session-id', 'session-1');
  // discard_draft waits for the in-flight configure_session so it never races the backend.
  expect(await page.evaluate(() => (window as BootWindow).__discarded ?? [])).toEqual([]);

  // Change Default agent to Codex and press New task while the abandoned correction is still held.
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await settings.locator('#default-provider').click();
  await page.getByRole('menuitemradio', { name: /^Codex/ }).click();
  await expect(settings.locator('#default-provider')).toContainText('Codex');
  await settings.getByRole('button', { name: 'Back to the workspace' }).click();

  await page.evaluate(() => { (window as BootWindow).__holdDraft = false; });
  await page.locator('.sidebar-actions .new-task-button').click();
  await expect(page.locator('.new-task-welcome')).toBeVisible({ timeout: 10_000 });
  await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
  const freshDraft = (await prompt.getAttribute('data-session-id'))!;
  expect(freshDraft).not.toBe(draft);
  await expect(page.locator('#model-picker-trigger [data-logo]')).toHaveAttribute('data-logo', 'codex');

  // Releasing the abandoned draft's correction finishes cleanly and discards it from storage.
  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__discarded ?? []), { timeout: 10_000 }).toEqual([draft]);
  const stored = await page.evaluate(async ([oldId, newId]) => {
    const preview = await import('/src/preview.ts');
    const oldTask = await preview.invoke('get_task', { sessionId: oldId }).catch(() => null);
    const freshTask = await preview.invoke('get_task', { sessionId: newId }) as { id: string; provider: string; draft: boolean };
    return { oldTask, freshTask };
  }, [draft, freshDraft] as const);
  expect(stored.oldTask).toBeNull();
  expect(stored.freshTask).toMatchObject({ id: freshDraft, provider: 'codex', draft: true });
});

for (const timing of ['before-providers', 'during-correction'] as const) {
  test(`automatic Team (${timing}) waits for provisional correction and never locks in an uninstalled lead`, async ({ page }) => {
    test.setTimeout(60_000);
    let draft: string;
    if (timing === 'before-providers') {
      await slowProviders(page, [{ id: 'antigravity', name: 'Antigravity', installed: true, models: [] }], true);
      await page.goto('/');
      await paintedBeforeProviders(page, 25_000);
      await page.waitForTimeout(PROVIDERS_DELAY + 300);
      await page.locator('.sidebar-actions .new-task-button').click();
      await expect(page.locator('.new-task-welcome')).toBeVisible({ timeout: 10_000 });
      await expect(page.locator('#prompt')).not.toHaveAttribute('data-session-id', /^pending-draft:/);
      draft = (await page.locator('#prompt').getAttribute('data-session-id'))!;
      await expect(page.locator('#model-picker-trigger [data-logo]')).toHaveAttribute('data-logo', 'antigravity');

      await page.locator('#team-trigger').click();
      await page.getByRole('dialog', { name: 'Team', exact: true }).getByRole('menuitemradio', { name: 'Balanced team', exact: true }).click();
      await page.waitForTimeout(200);
      expect(await page.evaluate(() => (window as BootWindow).__teamConfigured ?? [])).toEqual([]);

      await page.evaluate(() => { (window as BootWindow).__holdConfigure = true; });
      await release(page);
      await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();
      await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseConfigure), { timeout: 10_000 }).toBe('function');
      await page.waitForTimeout(200);
      expect(await page.evaluate(() => (window as BootWindow).__teamConfigured ?? [])).toEqual([]);
    } else {
      draft = await heldCorrection(page, { openPicker: false });
      await page.locator('#team-trigger').click();
      await page.getByRole('dialog', { name: 'Team', exact: true }).getByRole('menuitemradio', { name: 'Balanced team', exact: true }).click();
      await page.waitForTimeout(200);
      expect(await page.evaluate(() => (window as BootWindow).__teamConfigured ?? [])).toEqual([]);
    }

    await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
    await expect.poll(() => page.evaluate(() => (window as BootWindow).__teamConfigured ?? []), { timeout: 10_000 })
      .toEqual([{ sessionId: draft, lead: 'claude', auto: true }]);
    await expect(page.locator('#team-trigger')).toHaveAttribute('data-on', '');
    await expect(page.locator('#model-picker-trigger [data-logo]')).toHaveAttribute('data-logo', 'claude');
    const savedLead = await page.evaluate(async id => {
      const preview = await import('/src/preview.ts');
      const task = await preview.invoke('get_task', { sessionId: id }) as { provider: string };
      const team = await preview.invoke('architect_get', { sessionId: id }) as { config?: { auto?: boolean } } | null;
      const profiles = await preview.invoke('architect_profiles', {}) as { lastSetup?: { architect: { provider: string } } | null };
      return { teamAuto: Boolean(team?.config?.auto), taskProvider: task.provider, lastSetupLead: profiles.lastSetup?.architect.provider ?? null };
    }, draft);
    expect(savedLead.teamAuto).toBe(true);
    expect(savedLead.taskProvider).toBe('claude');
    expect(savedLead.lastSetupLead).not.toBe('antigravity');
  });
}

test('starting a provisional board task during an in-flight correction waits for correction before starting', async ({ page }) => {
  test.setTimeout(60_000);
  await slowProviders(page, [{ id: 'antigravity', name: 'Antigravity', installed: true, models: [] }], true);
  await page.goto('/');
  await paintedBeforeProviders(page, 25_000);

  await page.getByRole('button', { name: /^Workspace view: / }).click();
  await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click();
  await page.waitForTimeout(PROVIDERS_DELAY + 300);

  await page.getByRole('button', { name: 'Add task', exact: true }).click();
  const form = page.locator('#board-task-form');
  await expect(form).toBeVisible({ timeout: 10_000 });
  await form.locator('#board-task-title').fill('Provisional board task');
  await form.getByRole('button', { name: 'Add to pending', exact: true }).click();
  await expect(form).toBeHidden({ timeout: 10_000 });

  const taskId = await page.evaluate(async () => {
    const preview = await import('/src/preview.ts');
    const tasks = await preview.invoke('list_sessions', {}) as { id: string; title: string }[];
    return tasks.find(item => item.title === 'Provisional board task')?.id ?? null;
  });
  expect(taskId).toBeTruthy();

  await page.evaluate(() => { (window as BootWindow).__holdConfigure = true; });
  await release(page);
  await expect.poll(() => answered(page), { timeout: 10_000 }).not.toBeNull();
  await expect.poll(() => page.evaluate(() => typeof (window as BootWindow).__releaseConfigure), { timeout: 10_000 }).toBe('function');

  // Click Start while provisional correction is in flight.
  await page.locator(`button[data-action="board-start"][data-id="${taskId}"]`).first().click();
  await page.waitForTimeout(250);
  expect(await page.evaluate(() => (window as BootWindow).__boardStarted ?? [])).toEqual([]);

  await page.evaluate(() => (window as BootWindow).__releaseConfigure!());
  await expect.poll(() => page.evaluate(() => (window as BootWindow).__boardStarted ?? []), { timeout: 10_000 })
    .toEqual([{ sessionId: taskId, provider: 'claude', model: 'sonnet' }]);
});
