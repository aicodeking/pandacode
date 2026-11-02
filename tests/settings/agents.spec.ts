import { expect, test, type Page } from '@playwright/test';
import { back, dialog, open, panel, prompt, settings, tab } from './helpers';
import { showHarness } from '../model-picker-helper';

const providerCalls = (page: Page) => page.evaluate(() => (window as any).__settingsProviders.calls);

test('settings organization selects the default provider and model without changing the current task', async ({ page }) => {
  await open(page);
  const selected = await page.locator('.task-item.selected').getAttribute('data-id');
  const currentModel = await page.locator('#model-picker-trigger').textContent();
  await prompt(page).fill('Keep this draft while selecting defaults.');
  await settings(page);
  await tab(page, 'Agents').click();
  await page.getByRole('button', { name: 'Default agent for new tasks', exact: true }).click();
  await page.getByRole('dialog', { name: 'Default agent', exact: true }).getByRole('menuitemradio', { name: 'Claude Code', exact: true }).click();
  const model = page.getByRole('button', { name: 'Default model for new tasks', exact: true });
  await model.click();
  await page.locator('.model-menu-option[data-provider="claude"][data-model="opus"]').click();
  await expect(model).toContainText('Opus');
  await back(page).click();
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', selected!);
  await expect(page.locator('#model-picker-trigger')).toHaveText(currentModel!);
  await expect(prompt(page)).toHaveValue('Keep this draft while selecting defaults.');
  await page.locator('.new-task-button').click();
  await expect(page.locator('#model-picker-trigger')).toContainText('Opus');
  await expect(page.locator('#model-picker-trigger .provider-logo[data-provider="claude"]')).toBeVisible();
  await page.locator('#model-picker-trigger').click();
  await showHarness(page, 'codex');
  await page.locator('.model-menu-option[data-provider="codex"][data-model="default"]').click();
  await page.locator('.new-task-button').click();
  await expect(page.locator('#model-picker-trigger')).toContainText('Opus');
  await expect(page.locator('#model-picker-trigger .provider-logo[data-provider="claude"]')).toBeVisible();
  await page.reload();
  await expect(prompt(page)).toBeEnabled();
  await settings(page);
  await tab(page, 'Agents').click();
  await expect(model).toContainText('Opus');
  await page.getByRole('button', { name: 'Default agent for new tasks', exact: true }).click();
  await page.getByRole('dialog', { name: 'Default agent', exact: true }).getByRole('menuitemradio', { name: 'Kimi Code', exact: true }).click();
  await expect(model).not.toContainText('Opus');
});

test('settings organization disables a harness whose default model catalog failed and recovers', async ({ page }) => {
  await open(page);
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    await route.fulfill({ response, body: source.replace(/switch\s*\(command\)\s*\{/, `
      if (command === 'list_provider_models' && args.provider === 'claude' && !window.__allowDefaultModels) throw new Error('Catalog unavailable');
      switch (command) {
    `) });
  });
  await page.reload();
  await expect(prompt(page)).toBeEnabled();
  await settings(page);
  await tab(page, 'Agents').click();
  const model = page.getByRole('button', { name: 'Default model for new tasks', exact: true });
  await model.click();
  const picker = page.getByRole('dialog', { name: 'Harness and model', exact: true });
  await expect(picker.locator('[data-tip="Catalog unavailable"]').first()).toBeAttached();
  await expect(picker.locator('.model-menu-option[data-provider="claude"]').first()).toBeDisabled();
  await page.keyboard.press('Escape');
  await page.evaluate(() => { (window as any).__allowDefaultModels = true; });
  await model.click();
  await expect(picker.locator('.model-menu-option[data-provider="claude"][data-model="opus"]')).toBeEnabled();
  await expect(picker.locator('[data-tip]')).toHaveCount(0);
});

for (const pending of [false, true]) {
  test(`settings organization refreshes models for an unchanged executable with ${pending ? 'an older request still pending' : 'a cached catalog'}`, async ({ page }) => {
    await page.addInitScript(() => {
      localStorage.setItem('pandacode.provider', 'antigravity');
      localStorage.setItem('pandacode.model.antigravity', 'model-a');
    });
    await page.route('**/src/preview.ts*', async route => {
      const response = await route.fetch();
      const source = await response.text();
      const marker = /switch\s*\(command\)\s*\{/;
      expect(source).toMatch(marker);
      await route.fulfill({ response, body: source.replace(marker, `
        window.__refreshModels ??= { calls: 0, discoveries: [], firstFinished: false };
        const refreshModels = window.__refreshModels;
        if (command === 'list_providers') {
          refreshModels.discoveries.push(Boolean(args.force));
          return structuredClone(providers.map(provider => provider.id === 'antigravity'
            ? {...provider, installed:true, path:'/sample/bin/agy_acp_server.par', version:'ACP', models:[]}
            : provider));
        }
        if (command === 'list_provider_models' && args.provider === 'antigravity') {
          const first = ++refreshModels.calls === 1;
          const models = [{id:'model-a', name:first ? 'Old model name' : 'Fresh model name', description:''}];
          if (first && ${pending}) await new Promise(resolve => refreshModels.releaseFirst = resolve);
          if (first) refreshModels.firstFinished = true;
          return models;
        }
        switch (command) {
      `) });
    });
    await page.goto('/', { waitUntil: 'domcontentloaded' });
    await expect(prompt(page)).toBeEnabled();
    await page.locator('.new-task-button').click();
    const calls = () => page.evaluate(() => (window as any).__refreshModels.calls);
    await expect.poll(calls).toBe(1);
    const trigger = page.getByRole('button', { name: /^Model: / });
    if (!pending) await expect(trigger).toContainText('Old model name');
    await settings(page);
    await tab(page, 'Agents').click();
    const refresh = page.getByRole('button', { name: 'Refresh agents', exact: true });
    await expect(refresh).toBeEnabled();
    const before = await page.evaluate(() => (window as any).__refreshModels.discoveries.length);
    await refresh.click();
    await expect.poll(() => page.evaluate(() => (window as any).__refreshModels.discoveries.length)).toBe(before + 1);
    await expect(refresh).toBeEnabled();
    expect(await page.evaluate(() => (window as any).__refreshModels.discoveries.at(-1))).toBe(true);
    await back(page).click();
    await expect(dialog(page)).toBeHidden();
    await trigger.click();
    const picker = page.getByRole('dialog', { name: 'Harness and model', exact: true });
    await expect.poll(calls).toBe(2);
    await expect(picker.getByRole('option', { name: 'Antigravity · Fresh model name', exact: true })).toBeVisible();
    if (pending) {
      await page.evaluate(() => (window as any).__refreshModels.releaseFirst());
      await expect.poll(() => page.evaluate(() => (window as any).__refreshModels.firstFinished)).toBe(true);
      await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => resolve())));
    }
    await expect(trigger).toContainText('Fresh model name');
    await page.keyboard.press('Escape');
    await trigger.click();
    await expect(picker.getByRole('option', { name: 'Antigravity · Fresh model name', exact: true })).toBeVisible();
    await expect(picker.getByRole('option', { name: 'Antigravity · Old model name', exact: true })).toHaveCount(0);
    expect(await calls()).toBe(2);
  });
}

test('settings organization shows General at once and supports keyboard groups during agent discovery', async ({ page }) => {
  await open(page);
  const startupCalls = await providerCalls(page);
  await page.evaluate(() => { (window as any).__settingsProviders.hold = true; });
  await settings(page);
  await tab(page, 'General').click();
  await expect(page.getByRole('group', { name: 'Interface size', exact: true })).toBeVisible();
  await expect(page.getByRole('checkbox', { name: 'Compact conversation', exact: true })).toBeVisible();
  await expect(page.getByRole('button', { name: 'Default agent for new tasks', exact: true })).toBeHidden();
  await expect(page.getByRole('button', { name: 'Refresh agents', exact: true })).toBeHidden();
  expect(await providerCalls(page)).toBe(startupCalls);
  const retainedGeneral = await panel(page, 'General').elementHandle();
  await tab(page, 'General').focus();
  await page.keyboard.press('ArrowDown');
  await expect(tab(page, 'Notifications')).toBeFocused();
  expect(await providerCalls(page)).toBe(startupCalls);
  await page.keyboard.press('ArrowDown');
  await expect(tab(page, 'Appearance')).toBeFocused();
  expect(await providerCalls(page)).toBe(startupCalls);
  await page.keyboard.press('ArrowDown');
  await expect(tab(page, 'Voice')).toBeFocused();
  expect(await providerCalls(page)).toBe(startupCalls);
  await page.keyboard.press('ArrowDown');
  await expect(tab(page, 'Agents')).toBeFocused();
  await expect(tab(page, 'Agents')).toHaveAttribute('aria-selected', 'true');
  await expect(panel(page, 'Harnesses')).toBeVisible();
  await expect.poll(() => providerCalls(page)).toBe(startupCalls + 1);
  await expect(page.getByRole('button', { name: 'Refresh agents', exact: true })).toBeDisabled();
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('ArrowUp');
  await page.keyboard.press('ArrowUp');
  await expect(tab(page, 'General')).toBeFocused();
  await expect(tab(page, 'General')).toHaveAttribute('aria-selected', 'true');
  await expect(panel(page, 'General')).toBeVisible();
  await page.evaluate(() => { const request = (window as any).__settingsProviders; request.hold = false; request.release(); });
  await expect.poll(() => page.evaluate(() => (window as any).__settingsProviders.pending)).toBe(false);
  await expect(tab(page, 'General')).toHaveAttribute('aria-selected', 'true');
  expect(await retainedGeneral!.evaluate(node => node.isConnected)).toBe(true);
  await page.keyboard.press('End');
  await expect(tab(page, 'About')).toBeFocused();
  await expect(tab(page, 'About')).toHaveAttribute('aria-selected', 'true');
  await page.keyboard.press('Home');
  await expect(tab(page, 'Recommended')).toBeFocused();
  await expect(tab(page, 'Recommended')).toHaveAttribute('aria-selected', 'true');
  expect(await providerCalls(page)).toBe(startupCalls + 1);
});

test('settings organization keeps agent diagnostics collapsed and retains the default agent across reopening', async ({ page }) => {
  await open(page);
  await settings(page);
  await tab(page, 'Agents').click();
  await expect(page.getByRole('button', { name: 'Refresh agents', exact: true })).toBeEnabled();
  for (const [id, name] of [['claude', 'Claude Code'], ['codex', 'Codex'], ['kimi', 'Kimi Code']]) {
    const row = dialog(page).locator('.provider-diagnostic').filter({ has: page.locator(`.provider-logo[data-provider="${id}"]`) });
    await expect(row).toBeVisible();
    await expect(row.locator('summary')).toContainText(name);
    await expect(row.locator('code')).toBeHidden();
    await row.locator('summary').click();
    await expect(row.locator('code')).toContainText(`/sample/bin/${id}`);
    await expect(row.locator('code')).toBeVisible();
    await row.locator('summary').click();
    await expect(row.locator('code')).toBeHidden();
  }
  // Key-based plans are set up under Providers, not listed as agents.
  await expect(dialog(page).locator('.provider-diagnostic[data-provider="kilo"]')).toBeVisible();
  await expect(dialog(page).locator('.provider-diagnostic[data-provider="glm"], .provider-diagnostic[data-provider="mimo"]')).toHaveCount(0);
  const defaultAgent = page.getByRole('button', { name: 'Default agent for new tasks', exact: true });
  await defaultAgent.click();
  await page.getByRole('dialog', { name: 'Default agent', exact: true }).getByRole('menuitemradio', { name: 'Kimi Code', exact: true }).click();
  await expect(defaultAgent).toHaveText('Kimi Code');
  await expect.poll(() => page.evaluate(() => localStorage.getItem('pandacode.provider'))).toBe('kimi');
  await back(page).click();
  await expect(dialog(page)).toBeHidden();
  await page.reload();
  await expect(prompt(page)).toBeEnabled();
  await settings(page);
  await tab(page, 'Agents').click();
  await expect(defaultAgent).toHaveText('Kimi Code');
});

test('settings agents run the quick test on an installed agent', async ({ page }) => {
  await open(page);
  await settings(page);
  await tab(page, 'Agents').click();
  const row = dialog(page).locator('.provider-diagnostic[data-provider="claude"]');
  await row.locator('summary').click();
  const status = row.locator('.provider-test [role="status"]');
  await row.getByRole('button', { name: 'Test Claude Code', exact: true }).click();
  await expect(status).toContainText('Working');
  await expect(row.locator('.provider-test p')).toContainText('sample 1.2.3');
  await page.evaluate(() => { (globalThis as any).__providerTestFail = true; });
  await row.getByRole('button', { name: 'Test Claude Code', exact: true }).click();
  await expect(status).toContainText('Failed');
  await expect(row.locator('.provider-test p')).toContainText('exited with 1');
});

test('settings organization does not let a late provider refresh replace wallpaper controls or the draft', async ({ page }) => {
  await open(page);
  await prompt(page).fill('Keep my task draft through settings refresh.');
  const retainedPrompt = await prompt(page).elementHandle();
  await settings(page);
  await tab(page, 'Agents').click();
  const refresh = page.getByRole('button', { name: 'Refresh agents', exact: true });
  await expect(refresh).toBeEnabled();
  await page.evaluate(() => { (window as any).__settingsProviders.hold = true; });
  await refresh.click();
  await expect.poll(() => page.evaluate(() => (window as any).__settingsProviders.pending)).toBe(true);
  await expect(refresh).toBeDisabled();
  await tab(page, 'Appearance').click();
  await page.getByRole('checkbox', { name: 'Wallpapers', exact: true }).check();
  const blur = page.getByRole('slider', { name: 'Wallpaper blur', exact: true });
  await expect(blur).toBeVisible();
  await blur.focus();
  await page.keyboard.press('End');
  const retainedBlur = await blur.elementHandle();
  await page.evaluate(() => { const request = (window as any).__settingsProviders; request.hold = false; request.release(); });
  await expect.poll(() => page.evaluate(() => (window as any).__settingsProviders.pending)).toBe(false);
  await expect(dialog(page).getByRole('heading', { name: 'Wallpapers', exact: true })).toBeVisible();
  await expect(blur).toHaveValue('24');
  expect(await retainedBlur!.evaluate(node => node.isConnected)).toBe(true);
  await expect(tab(page, 'Appearance')).toHaveAttribute('aria-selected', 'true');
  await back(page).click();
  await expect(dialog(page)).toBeHidden();
  await expect(prompt(page)).toHaveValue('Keep my task draft through settings refresh.');
  expect(await retainedPrompt!.evaluate(node => node === document.querySelector('#prompt'))).toBe(true);
});

// `providers.rs` reports "ACP" only for the standalone server binary; an `agy` CLI that answers no
// version reports "", so its row reads as any other installed agent.
for (const { path, version, installed, reported } of [
  { path: '/sample/bin/agy', version: '', installed: 'Installed', reported: 'Not reported' },
  { path: '/sample/bin/agy_acp_server.par', version: 'ACP', installed: 'ACP installed', reported: 'ACP' },
]) {
  test(`settings organization lists Antigravity at ${path} as "${installed}"`, async ({ page }) => {
    await page.route('**/src/preview.ts*', async route => {
      const response = await route.fetch();
      const source = await response.text();
      const marker = /switch\s*\(command\)\s*\{/;
      expect(source).toMatch(marker);
      // Swap the sample entry rather than answering `list_providers` here, so the preview's version
      // probe still reports it and the row stops showing "Checking…".
      await route.fulfill({ response, body: source.replace(marker, `
        if (command === 'list_providers') {
          const index = providers.findIndex(provider => provider.id === 'antigravity');
          providers[index] = {...providers[index], installed:true, path:${JSON.stringify(path)}, version:${JSON.stringify(version)}};
        }
        switch (command) {
      `) });
    });
    await page.goto('/');
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    await tab(page, 'Agents').click();
    const row = dialog(page).locator('.provider-diagnostic[data-provider="antigravity"]');
    await expect(row.locator('.settings-installed')).toHaveText(installed);
    await expect(row.locator('summary')).toHaveAttribute('aria-label', 'Antigravity details, Installed');
    await row.locator('summary').click();
    await expect(row.locator('.settings-provider-version')).toHaveText(reported);
    await expect(row.locator('code')).toHaveText(path);
  });
}

test('Antigravity installation and connection readiness are distinct with explicit retry', async ({ page }) => {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    await route.fulfill({response, body: (await response.text()).replace(/switch\s*\(command\)\s*\{/, `
      window.__readinessChecks ??= 0;
      if (command === 'provider_check_connection') {
        window.__readinessChecks++;
        return window.__readinessChecks === 1
          ? {installed:true,acpReady:true,sessionReady:false,state:'authenticationRequired',message:'Sign in to the ACP server, then check again.'}
          : {installed:true,acpReady:true,sessionReady:true,state:'ready',message:'ACP session is ready. No prompt was sent.'};
      }
      switch(command) {
    `)});
  });
  await page.goto('/');
  await page.getByRole('button', {name:'Settings',exact:true}).click();
  await tab(page, 'Agents').click();
  const row = page.locator('.provider-diagnostic[data-provider="antigravity"]');
  await row.locator('summary').click();
  const check = row.locator('.provider-readiness');
  await expect(check.getByRole('status')).toHaveText('Connection not checked');
  expect(await page.evaluate(() => (window as any).__readinessChecks)).toBe(0);
  await check.getByRole('button', {name:'Check connection',exact:true}).click();
  await expect(check.getByRole('status')).toHaveText('Sign-in required');
  await expect(check).toContainText('Sign in to the ACP server');
  await check.getByRole('button', {name:'Check again',exact:true}).click();
  await expect(check.getByRole('status')).toHaveText('Connection ready');
  await expect(check).toContainText('No prompt was sent');
});

test('Model routing is its own Agents page and mounts only when shown', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'Agents', exact: true }).click();
  await page.getByRole('tab', { name: 'Agent teams', exact: true }).click();
  await expect(page.locator('#settings-panel-teams #agent-teams-settings')).not.toBeEmpty();
  await expect(page.locator('#model-routing-settings')).toBeEmpty();
  await page.getByRole('tab', { name: 'Model routing', exact: true }).click();
  await expect(page.locator('#model-routing-settings .model-routing')).toBeVisible();
});

/* Speculative pre-warm requires explicit opt-in. The browser preview uses its real non-desktop
 * detection, so it exercises persistence through the same preference setter as the desktop switch. */
type WarmRequest = { sessionId: string; seq: number; reason?: string };
const warmRequests = (page: Page) => page.evaluate(() => ((window as unknown as { __previewHints: { prewarmRequests?: WarmRequest[] } }).__previewHints.prewarmRequests ?? []).map(r => r.reason));
const promptBox = (page: Page) => page.getByRole('textbox', { name: 'Message your coding agent', exact: true });
const setWarmUp = (page: Page, on: boolean) => page.evaluate(async on => {
  const path = '/src/prewarm.ts';
  const { setPrewarmEnabled } = await import(/* @vite-ignore */ path);
  setPrewarmEnabled(on);
}, on);

for (const saved of [null, 'true']) test(`settings organization warm-up defaults on (${saved ?? 'unset'})`, async ({ page }) => {
  if (saved !== null) await page.addInitScript(saved => localStorage.setItem('pandacode.prewarmClaude', saved), saved);
  await page.goto('/');
  await expect(promptBox(page)).toBeEnabled();
  await expect.poll(() => warmRequests(page)).toEqual(['dwell']);
});

test('settings organization saved warm-up opt-out suppresses all requests', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.prewarmClaude', '0'));
  await page.goto('/');
  await expect(promptBox(page)).toBeEnabled();
  await promptBox(page).click();
  await promptBox(page).pressSequentially('Fix the test');
  await page.locator('#composer .send-button').hover();
  await page.waitForTimeout(2_000);
  expect(await warmRequests(page), 'no dwell, typing or intent warm after opt-out').toEqual([]);
  await settings(page);
  await tab(page, 'Agents').click();
  expect(await page.evaluate(() => '__TAURI_INTERNALS__' in window)).toBe(false);
  await expect(panel(page, 'Harnesses').getByRole('checkbox', { name: 'Warm up Claude ahead of time', exact: true }), 'browser preview has no desktop warm-up switch').toHaveCount(0);
});

test('settings organization warm-up persists explicit enable and disable and retires the spare', async ({ page }) => {
  await page.goto('/');
  await expect(promptBox(page)).toBeEnabled();
  await setWarmUp(page, true);
  expect(await page.evaluate(() => localStorage.getItem('pandacode.prewarmClaude'))).toBe('1');
  await page.reload();
  await expect(promptBox(page)).toBeEnabled();
  await expect.poll(() => warmRequests(page), { message: 'explicit enable survives reload and warms at dwell' }).toEqual(['dwell']);
  await setWarmUp(page, false);
  expect(await page.evaluate(() => localStorage.getItem('pandacode.prewarmClaude'))).toBe('0');
  await expect.poll(() => page.evaluate(() => ((window as unknown as { __previewHints: { prewarmCancellations?: unknown[] } }).__previewHints.prewarmCancellations ?? []).length), { message: 'the live spare is retired' }).toBe(1);
  await page.reload();
  await expect(promptBox(page)).toBeEnabled();
  await promptBox(page).click();
  await promptBox(page).pressSequentially('Fix the test');
  await page.locator('#composer .send-button').hover();
  await page.waitForTimeout(2_000);
  expect(await warmRequests(page), 'disabled preference survives reload and stops every warm request').toEqual([]);
});

test('settings organization warm-up with reduced data skips dwell but still warms on intent', async ({ page }) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, 'connection', { configurable: true, value: { saveData: true } });
  });
  await page.goto('/');
  await expect(promptBox(page)).toBeEnabled();
  await page.waitForTimeout(2_000);
  expect(await warmRequests(page), 'no dwell warm on Save-Data').toEqual([]);
  // A click into the prompt is intent to write: it still warms.
  await promptBox(page).click();
  await expect.poll(() => warmRequests(page)).toEqual(['intent']);
});
