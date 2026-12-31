import { pickModel, showHarness } from './model-picker-helper';
import { expect, test, type Page } from '@playwright/test';

test('global and per-provider environment variables are added, shown, replaced, toggled, and removed', async ({ page }) => {
  const errors: string[] = []; page.on('pageerror', error => errors.push(error.message));
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click(); await settings.getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();

  // The global set applies to every harness and a plain value stays visible.
  const global = page.locator('#global-environment');
  await global.getByLabel('Variable name').fill('HTTPS_PROXY');
  await global.getByLabel('Variable value').fill('http://127.0.0.1:7890');
  await global.getByRole('button', { name: 'Add', exact: true }).click();
  await expect(global.locator('.connection-env-var code').first()).toHaveText('HTTPS_PROXY');
  await expect(global.locator('.connection-env-var .connection-env-value')).toHaveText('http://127.0.0.1:7890');
  await expect(global.getByLabel('Variable name')).toHaveValue('');

  // A second variable on the same set; an invalid name is refused with the reason.
  await global.getByLabel('Variable name').fill('NO_PROXY');
  await global.getByLabel('Variable value').fill('localhost,127.0.0.1');
  await global.getByRole('button', { name: 'Add', exact: true }).click();
  await expect(global.locator('.connection-env-var')).toHaveCount(2);
  await global.getByLabel('Variable name').fill('BAD-NAME');
  await global.getByRole('button', { name: 'Add', exact: true }).click();
  await expect(page.locator('.connection-feedback')).toContainText('letters, digits and underscores');

  // A provider card carries its own variables and the global toggle (on by default).
  const claude = page.locator('#claude-connection');
  await claude.locator('details.connection-env > summary').click();
  await expect(claude.getByRole('checkbox', { name: 'Use global environment variables' })).toBeChecked();
  await claude.getByLabel('Variable name').fill('CLAUDE_CODE_EXTRA');
  await claude.getByLabel('Variable value').fill('1');
  await claude.locator('form[data-env-provider="claude"]').getByRole('button', { name: 'Add', exact: true }).click();
  await expect(claude.locator('.connection-env-var')).toHaveCount(1);
  await expect(claude.locator('.connection-env-var code').first()).toHaveText('CLAUDE_CODE_EXTRA');
  await expect(claude.locator('.connection-env-var .connection-env-value')).toHaveText('1');

  // Replace edits a plain value in place and never pre-fills the saved one.
  await claude.getByRole('button', { name: 'Replace CLAUDE_CODE_EXTRA' }).click();
  const replacement = claude.locator('.connection-env-replace input');
  await expect(replacement).toHaveValue('');
  await replacement.fill('2');
  await replacement.press('Enter');
  await expect(claude.locator('.connection-env-var .connection-env-value')).toHaveText('2');

  // Toggling the global set off for one provider leaves the others alone.
  await claude.getByRole('checkbox', { name: 'Use global environment variables' }).uncheck();
  await expect(claude.getByRole('checkbox', { name: 'Use global environment variables' })).not.toBeChecked();
  const glm = page.locator('#claude-connection + .connection-card');
  await glm.locator('details.connection-env > summary').click();
  await expect(glm.getByRole('checkbox', { name: 'Use global environment variables' })).toBeChecked();

  // Removing a variable takes it off the list again.
  await claude.getByRole('button', { name: 'Remove CLAUDE_CODE_EXTRA' }).click();
  await expect(claude.locator('.connection-env-var')).toHaveCount(0);
  await global.getByRole('button', { name: 'Remove HTTPS_PROXY' }).click();
  await expect(global.locator('.connection-env-var')).toHaveCount(1);
  expect(errors).toEqual([]);
});

test('proxies are saved, activated, masked, and can be turned off per harness', async ({ page }) => {
  const errors: string[] = []; page.on('pageerror', error => errors.push(error.message));
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click(); await settings.getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  await expect(page.locator('#global-environment')).toHaveJSProperty('open', true);

  // A saved proxy shows a masked URL and its no-proxy list, and never the password it was given.
  const proxiesCard = page.locator('#proxies');
  const proxyList = proxiesCard.locator('.proxy-list');
  const form = proxiesCard.locator('#proxy-form');
  const globalNoProxy = proxiesCard.locator('#proxy-global-noproxy');
  const saveGlobalNoProxy = proxiesCard.locator('[data-save-global-noproxy]');
  await expect(proxiesCard.locator('.proxy-global small')).toContainText('loopback and private ranges, which are always included');
  await globalNoProxy.fill('  .corp.example, 10.20.0.0/16  ');
  await saveGlobalNoProxy.click();
  await expect(page.locator('.connection-feedback')).toHaveText('Global no-proxy list saved.');
  await expect(globalNoProxy).toHaveValue('.corp.example, 10.20.0.0/16');
  await globalNoProxy.fill('');
  await saveGlobalNoProxy.click();
  await expect(page.locator('.connection-feedback')).toHaveText('Global no-proxy list cleared.');
  await expect(globalNoProxy).toHaveValue('');
  // Enter saves only this field, leaving the add-proxy form untouched.
  await globalNoProxy.fill('.enter.example');
  await globalNoProxy.press('Enter');
  await expect(page.locator('.connection-feedback')).toHaveText('Global no-proxy list saved.');
  await expect(globalNoProxy).toHaveValue('.enter.example');
  await globalNoProxy.fill('');
  await saveGlobalNoProxy.click();
  await expect(page.locator('.connection-feedback')).toHaveText('Global no-proxy list cleared.');

  await form.getByLabel('Name', { exact: true }).fill('Office proxy');
  await form.getByLabel('Proxy URL', { exact: true }).fill('http://user:secret@proxy.example:3128');
  await form.getByLabel('No proxy for', { exact: true }).fill('*.internal');
  await proxiesCard.getByRole('button', { name: 'Add proxy', exact: true }).click();
  const row = proxyList.locator('.proxy-row').filter({ hasText: 'Office proxy' });
  await expect(row).toBeVisible();
  await expect(row.locator('.proxy-name')).toHaveText('Office proxy');
  await expect(row.locator('code')).toHaveText('http://***@proxy.example:3128');
  await expect(row.locator('.proxy-noproxy')).toHaveText('No proxy for *.internal');
  await expect(proxyList).not.toContainText('secret');

  const result = row.locator('[data-proxy-test]');
  await row.locator('[data-test-proxy]').click();
  await expect(result).toBeVisible();
  await expect(result).toHaveAttribute('data-status', 'ok');
  await expect(result).toHaveText('The proxy answered. Traffic through it can reach the internet. (53 ms)');
  await expect(row.getByRole('button', { name: 'Test', exact: true })).toBeEnabled();
  await expect(proxyList).not.toContainText('secret');

  // Only cards with a proxy toggle follow the active harness proxy, not Local Models.
  const harnessCount = await settings.locator('[data-use-global-proxy]').count();
  expect(harnessCount).toBeGreaterThan(1);
  const active = row.getByRole('radio', { name: /Active/ });
  await active.check();
  await expect(active).toBeChecked();
  await expect(proxyList.locator('.proxy-usage')).toHaveText(`${harnessCount} harnesses`);
  await expect(result).toBeHidden();
  await row.locator('[data-test-proxy]').click();
  await expect(result).toHaveAttribute('data-status', 'ok');

  // Codex turns the global proxy off; its own select wakes up and picks the saved proxy.
  const codex = page.locator('.connection-card', { has: page.locator('form[data-env-provider="codex"]') });
  await codex.locator('details.connection-proxy > summary').click();
  const useGlobal = codex.locator('[data-use-global-proxy="codex"]');
  await expect(useGlobal).toBeChecked();
  await useGlobal.uncheck();
  await expect(useGlobal).not.toBeChecked();
  // Opting out drops Codex from the count; choosing the saved proxy for itself puts it back.
  await expect(proxyList.locator('.proxy-usage')).toHaveText(`${harnessCount - 1} harnesses`);
  await expect(result).toBeVisible();
  await expect(result).toHaveAttribute('data-status', 'ok');
  const harnessProxy = codex.getByRole('combobox', { name: 'Proxy for this harness' });
  await expect(harnessProxy).toBeEnabled();
  await harnessProxy.selectOption({ label: 'Office proxy' });
  await expect(harnessProxy).toHaveValue(/.+/);
  await expect(proxyList.locator('.proxy-usage')).toHaveText(`${harnessCount} harnesses`);

  // Editing clears row health; an empty URL tests the saved secret without exposing it.
  await row.getByRole('button', { name: 'Edit', exact: true }).click();
  await expect(result).toBeHidden();
  const formResult = form.locator('[data-proxy-test-form]');
  const formTest = form.locator('[data-test-proxy-form]');
  await expect(form.getByLabel('Proxy URL', { exact: true })).toHaveValue('');
  await formTest.click();
  await expect(formResult).toHaveAttribute('data-status', 'ok');
  await expect(formResult).toContainText('The proxy answered.');
  await expect(form).not.toContainText('secret');
  await form.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(formResult).toBeHidden();

  // Unsaved form probes report authentication and connection failures without creating rows.
  await formTest.click();
  await expect(form.getByLabel('Proxy URL', { exact: true })).toBeFocused();
  await expect(formResult).toBeHidden();
  await form.getByLabel('Proxy URL', { exact: true }).fill('http://auth.invalid:3128');
  await formTest.click();
  await expect(formResult).toBeVisible();
  await expect(formResult).toHaveAttribute('data-status', 'auth');
  await expect(formResult).toHaveText('The proxy requires a user name and password.');
  await form.getByLabel('Proxy URL', { exact: true }).fill('http://unreachable.invalid:3128');
  await formTest.click();
  await expect(formResult).toHaveAttribute('data-status', 'error');
  await expect(formResult).toHaveText('Could not reach the proxy. Check the address and that the proxy is running.');
  await expect(proxyList.locator('.proxy-name')).toHaveCount(1);
  await expect(proxiesCard).not.toContainText('secret');

  // Removing it takes the row away and the harness falls back to no proxy.
  await proxyList.getByRole('button', { name: 'Remove Office proxy' }).click();
  await expect(proxyList.locator('.proxy-row').filter({ hasText: 'Office proxy' })).toHaveCount(0);
  await expect(harnessProxy).toHaveValue('');
  expect(errors).toEqual([]);
});

test('every harness has environment settings, and all but GLM, MiMo and Alibaba an executable location', async ({ page }) => {
  const errors: string[] = []; page.on('pageerror', error => errors.push(error.message));
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await settings.getByRole('tab', { name: 'Providers', exact: true }).click();
  await expect(page.locator('form[data-env-provider="codex"]')).toHaveCount(1);

  const editors = await page.evaluate(() => ({
    env: [...document.querySelectorAll<HTMLFormElement>('form[data-env-provider]')].map(form => form.dataset.envProvider!),
    toggles: [...document.querySelectorAll<HTMLInputElement>('input[data-use-global]')].map(input => input.dataset.useGlobal!),
    executables: [...document.querySelectorAll<HTMLInputElement>('input[data-executable]')].map(input => input.dataset.executable!),
  }));
  // Mirrors providers::PROVIDERS, so a new harness has to show up here too.
  const roster = ['claude', 'codex', 'kimi', 'opencode', 'glm', 'antigravity', 'grok', 'mimo', 'alibaba', 'pi', 'deepseek', 'commandcode', 'cline', 'kilo', 'goose', 'qwen', 'letta', 'fx', 'omp', 'github-copilot', 'muse', 'devin', 'zcode', 'hermes', 'cursor', 'vibe'];
  expect([...editors.toggles].sort()).toEqual([...roster].sort());
  expect([...editors.env].sort()).toEqual(['*', ...roster].sort());
  expect([...editors.executables].sort()).toEqual(roster.filter(id => id !== 'glm' && id !== 'mimo' && id !== 'alibaba').sort());
  const vibe = page.locator('.connection-card', { has: page.locator('form[data-env-provider="vibe"]') });
  await expect(vibe.locator('h3 svg[data-provider="vibe"]')).toHaveAttribute('viewBox', '0 0 28 28');
  await expect(vibe).toContainText('signing in to its Mistral account or supplying an API key');

  // A generated card works like a hand-written one, and a plain value stays visible.
  const codex = page.locator('.connection-card', { has: page.locator('form[data-env-provider="codex"]') });
  await expect(codex.locator('h3')).toContainText('Codex');
  await expect(codex.locator('.connection-state')).toHaveText(/Installed/);
  await codex.locator('summary').first().click();
  await codex.locator('details.connection-env > summary').click();
  await expect(codex.getByRole('checkbox', { name: 'Use global environment variables' })).toBeChecked();
  await codex.getByLabel('Variable name').fill('CODEX_EXTRA');
  await codex.getByLabel('Variable value').fill('plain-value');
  await codex.getByRole('button', { name: 'Add', exact: true }).click();
  await expect(codex.locator('.connection-env-var code').first()).toHaveText('CODEX_EXTRA');
  await expect(codex.locator('.connection-env-var .connection-env-value')).toHaveText('plain-value');
  await codex.getByRole('button', { name: 'Remove CODEX_EXTRA' }).click();
  await expect(codex.locator('.connection-env-var')).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('a secret variable is masked, replaceable, never echoed, and offered on both lists', async ({ page }) => {
  const errors: string[] = []; page.on('pageerror', error => errors.push(error.message));
  // A secure store is what a secret needs; the browser preview cannot offer one,
  // so this test answers the configuration itself with one saved secret and one
  // saved plain variable.
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    await route.fulfill({ response, body: (await response.text()).replace(/switch\s*\(command\)\s*\{/, `
      if (command === 'provider_configuration') return Promise.resolve({ executablePaths: {}, providers: [['claude', 'Claude Code'], ['codex', 'Codex']], secureStorageAvailable: true, mimoEndpoints: [], globalEnvironment: [{ name: 'SHARED_TOKEN', secret: true }, { name: 'PLAIN_ONE', secret: false, value: 'visible-value' }], environment: {}, useGlobalEnvironment: {}, glmKeySaved: false, glmKeyFromEnvironment: false, mimoKeySaved: false, mimoKeyFromEnvironment: false, deepseekKeySaved: false, deepseekKeyFromEnvironment: false, commandcodeKeySaved: false, commandcodeKeyFromEnvironment: false, alibabaKeySaved: false, alibabaKeyFromEnvironment: false, mimoEndpoint: null, claudeConnectionMode: 'inherit', claudeCliRefresh: true });
      switch (command) {
    `) });
  });
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click(); await settings.getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor();

  // A plain variable shows its value; a secret shows a mask and never the value.
  const global = page.locator('#global-environment');
  await global.locator('summary').first().click();
  const plainRow = global.locator('.connection-env-var').filter({ hasText: 'PLAIN_ONE' });
  await expect(plainRow.locator('.connection-env-value')).toHaveText('visible-value');
  const secretRow = global.locator('.connection-env-var').filter({ hasText: 'SHARED_TOKEN' });
  await expect(secretRow.locator('.connection-env-masked')).toContainText('••••••••');
  await expect(secretRow.locator('.connection-env-value')).toHaveCount(0);
  await expect(secretRow).not.toContainText('visible-value');

  // Replacing a secret asks for a new value without ever pre-filling the old one.
  await global.getByRole('button', { name: 'Replace SHARED_TOKEN' }).click();
  const replacement = global.locator('.connection-env-replace input');
  await expect(replacement).toHaveValue('');
  await expect(replacement).toHaveAttribute('type', 'password');
  await replacement.press('Escape');
  await expect(global.locator('.connection-env-replace')).toHaveCount(0);

  // Both lists offer the Secret tickbox, and ticking it hides the typed value.
  const codexCard = page.locator('.connection-card', { has: page.locator('form[data-env-provider="codex"]') });
  await codexCard.locator('summary').first().click();
  await codexCard.locator('details.connection-env > summary').click();
  for (const form of [global.locator('form[data-env-provider="*"]'), codexCard.locator('form[data-env-provider="codex"]')]) {
    const tick = form.getByRole('checkbox', { name: 'Secret' });
    await expect(tick).toBeEnabled();
    const value = form.getByLabel('Variable value');
    await expect(value).toHaveJSProperty('type', 'text');
    await tick.check();
    await expect(value).toHaveJSProperty('type', 'password');
    await tick.uncheck();
    await expect(value).toHaveJSProperty('type', 'text');
  }
  expect(errors).toEqual([]);
});

test('generated cards draw a roster name as text and drop an id that is not plain', async ({ page }) => {
  const errors: string[] = []; page.on('pageerror', error => errors.push(error.message));
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    await route.fulfill({ response, body: (await response.text()).replace(/switch\s*\(command\)\s*\{/, `
      if (command === 'provider_configuration') return Promise.resolve({ executablePaths: {}, providers: [['codex', '<img src=x onerror="window.__xss=1">'], ['bad"><img src=x onerror="window.__xss=1">', 'Bad']], glmKeySaved: false, glmKeyFromEnvironment: false, mimoKeySaved: false, mimoKeyFromEnvironment: false, mimoEndpoint: null, mimoEndpoints: [], secureStorageAvailable: false });
      switch (command) {
    `) });
  });
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await settings.getByRole('tab', { name: 'Providers', exact: true }).click();
  const codex = page.locator('.connection-card', { has: page.locator('form[data-env-provider="codex"]') });
  await expect(codex.locator('h3')).toContainText('<img src=x');
  await expect(page.locator('.provider-connections img[src="x"]')).toHaveCount(0);
  await expect(page.locator('[data-executable^="bad"]')).toHaveCount(0);
  expect(await page.evaluate(() => (window as any).__xss)).toBeUndefined();
  expect(errors).toEqual([]);
});

test('provider connections expose Kilo models, approval modes and executable settings', async ({ page }, testInfo) => {
  await page.goto('/');
  await page.locator('.new-task-button').click();
  const trigger = page.getByRole('button', { name: /^Model: / });
  await trigger.click();
  const picker = page.getByRole('dialog', { name: 'Harness and model', exact: true });
  await showHarness(page, 'kilo');
  await expect(picker.locator('.model-menu-option[data-provider="kilo"][data-model="default"]')).toBeVisible();
  const model = picker.locator('.model-menu-option[data-provider="kilo"][data-model="kilo/anthropic/claude-sonnet-4.6"]');
  await expect(model).toContainText('Kilo Gateway/Anthropic: Claude Sonnet 4.6');
  await model.click();
  await expect(trigger).toContainText('Kilo');
  await page.locator('#mode-picker-trigger').click();
  const permissions = page.getByRole('dialog', { name: 'Permissions', exact: true });
  await expect(permissions.getByRole('menuitemradio')).toHaveCount(4);
  await permissions.getByRole('menuitemradio', { name: /Plan mode/ }).click();
  await expect(page.locator('#mode-picker-trigger')).toContainText('Plan mode');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click(); await settings.getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  const card = page.locator('.connection-card').filter({ has: page.getByRole('heading', { name: 'Kilo Code', exact: false }) });
  await expect(card.locator('h3 .provider-logo[data-provider="kilo"]')).toBeVisible();
  const ompCard = page.locator('.connection-card').filter({ has: page.getByRole('heading', { name: 'Oh My Pi', exact: false }) });
  await expect(ompCard.locator('h3 .provider-logo[data-provider="omp"]')).toBeVisible();
  await expect(card).toContainText('kilo auth login');
  await expect(card.getByRole('link', { name: 'Kilo CLI docs' })).toHaveAttribute('href', 'https://kilo.ai/docs/code-with-ai/platforms/cli');
  await card.locator('details.connection-path > summary').click();
  await expect(card.getByLabel('Kilo executable', { exact: true })).toBeVisible();
  await card.scrollIntoViewIfNeeded();
  await page.screenshot({ path: testInfo.outputPath('kilo-provider-settings.png') });
});

test('provider connections show the ZCode sign-in card', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click(); await settings.getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  const card = page.locator('.connection-card').filter({ has: page.getByRole('heading', { name: 'ZCode', exact: false }) });
  await expect(card).toContainText('Run zcode in a terminal and sign in');
  await expect(card.getByRole('link', { name: 'ZCode docs' })).toHaveAttribute('href', 'https://github.com/zai-org/ZCode');
});

test('provider connections show Claude credential conflicts and let users prefer the saved login', async ({ page }) => {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    await route.fulfill({ response, body: source.replace(/switch\s*\(command\)\s*\{/, `
      window.__claudeMode ??= 'inherit';
      if (command === 'provider_claude_status') return {
        mode:window.__claudeMode, source:window.__claudeMode === 'inherit' ? 'Environment API key' : 'Saved Claude login',
        environmentVariables:['ANTHROPIC_API_KEY','ANTHROPIC_BASE_URL'], endpoint:window.__claudeMode === 'inherit' ? 'https://gateway.example' : null,
        savedLogin:'signedIn', conflict:window.__claudeMode === 'inherit'
      };
      if (command === 'provider_set_claude_connection_mode') { window.__claudeMode=args.mode; return {...await invoke('provider_configuration'),claudeConnectionMode:args.mode}; }
      switch(command) {`) });
  });
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Agents', exact: true }).click(); await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  const card = page.locator('#claude-connection');
  await expect(card.getByRole('status')).toContainText('Environment API key');
  await expect(card).toContainText('https://gateway.example');
  await expect(card).toContainText('can override your saved Claude login');
  const mode = card.getByLabel('Claude connection', { exact: true });
  await expect(mode).toHaveValue('inherit');
  await mode.selectOption('subscription');
  await expect(card.getByRole('status')).toContainText('Saved Claude login');
  await expect(card.locator('.claude-auth-conflict')).toBeHidden();
  await expect(card.locator('.claude-auth-endpoint')).toBeHidden();
  expect(await page.evaluate(() => (window as any).__claudeMode)).toBe('subscription');
  await mode.selectOption('inherit');
  await expect(card.getByRole('status')).toContainText('Environment API key');
});

test('the Claude Code card lets PandaCode run Claude Code to refresh an expired login, on by default', async ({ page }) => {
  const calls: unknown[] = [];
  await page.exposeFunction('__refreshCall', (args: unknown) => { calls.push(args); });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    await route.fulfill({ response, body: source.replace(/switch\s*\(command\)\s*\{/, `
      if (command === 'provider_set_claude_cli_refresh') { await window.__refreshCall(args); await new Promise(resolve => setTimeout(resolve, 400)); }
      switch(command) {`) });
  });
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await settings.getByRole('tab', { name: 'Providers', exact: true }).click();
  const card = page.locator('#claude-connection');
  await card.locator(':scope > summary').click();
  const refresh = card.getByRole('switch', { name: 'Let PandaCode ask Claude Code for usage when it can’t read it' });
  await expect(refresh).toBeChecked(); // on by default
  await expect(refresh).toHaveAccessibleDescription(/^On by default\..*an expired login, a login it can’t read, a network error, or a rate limit once the server’s wait is over.*no model call.*never writes Claude Code credentials/);
  await expect(card.getByRole('img', { name: 'About asking Claude Code for usage' })).toBeVisible();
  await refresh.click();
  await expect(refresh).toBeDisabled(); // while saving, like the other controls
  await expect(refresh).toBeEnabled();
  await expect(refresh).not.toBeChecked();
  await expect(page.locator('#settings-panel-providers')).toContainText('PandaCode no longer runs Claude Code.');
  await refresh.click();
  await expect(refresh).toBeChecked();
  await expect(page.locator('#settings-panel-providers')).toContainText('PandaCode asks Claude Code for usage when it can’t read it.');
  expect(calls).toEqual([{ enabled: false }, { enabled: true }]);
});

test('provider connections opt in to Claude Code Mode at startup', async ({ page }) => {
  const calls: unknown[] = [];
  await page.exposeFunction('__codeModeCall', (args: unknown) => { calls.push(args); });
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    await route.fulfill({ response, body: source.replace(/switch\s*\(command\)\s*\{/, `
      if (command === 'provider_set_claude_code_mode') { await window.__codeModeCall(args); await new Promise(resolve => setTimeout(resolve, 400)); }
      switch(command) {`) });
  });
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await settings.getByRole('tab', { name: 'Providers', exact: true }).click();
  const card = page.locator('#claude-connection');
  await card.locator(':scope > summary').click();
  const toggle = card.getByRole('switch', { name: 'Enable Claude Code Mode' });
  await expect(toggle).not.toBeChecked(); // off by default
  await expect(toggle).toHaveAccessibleDescription(/off by default.*Claude Code 2\.1\.332.*resume tasks/);
  await expect(card.getByRole('img', { name: 'About Claude Code Mode' })).toBeVisible();
  await toggle.click();
  await expect(toggle).toBeDisabled(); // while saving, like the other controls
  await expect(toggle).toBeEnabled();
  await expect(toggle).toBeChecked();
  await expect(page.locator('#settings-panel-providers')).toContainText('Code Mode opt-in saved for Claude Code.');
  await toggle.click();
  await expect(toggle).not.toBeChecked();
  await expect(page.locator('#settings-panel-providers')).toContainText('Code Mode opt-in removed for Claude Code.');
  expect(calls).toEqual([{ enabled: true }, { enabled: false }]);
});

async function delayedConnections(page: Page): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    await route.fulfill({ response, body: source.replace(/switch\s*\(command\)\s*\{/, `
      if (command === 'provider_configuration') return new Promise(resolve => {
        window.releaseProviderConfiguration = () => resolve({ executablePaths: { opencode: '/installed/opencode', antigravity: '/installed/agy_acp_server.par', claude: '/installed/claude', codex: '/installed/codex', kimi: '/installed/kimi' }, providers: [['claude', 'Claude Code'], ['codex', 'Codex'], ['kimi', 'Kimi Code']], glmKeySaved: false, glmKeyFromEnvironment: false, mimoKeySaved: false, mimoKeyFromEnvironment: false, mimoEndpoint: 'token-plan-ams', mimoEndpoints: [{ id: 'token-plan-ams', url: 'https://token-plan-ams.xiaomimimo.com/anthropic', label: 'Token Plan · Europe cluster' }], secureStorageAvailable: false });
      });
      if (command === 'provider_set_executable') return new Promise(resolve => {
        window.releaseProviderSave = () => { delete window.releaseProviderSave; resolve({ executablePaths: { opencode: args.path.replaceAll('//', '/'), antigravity: '/installed/agy_acp_server.par', claude: '/installed/claude', codex: '/installed/codex', kimi: '/installed/kimi' }, providers: [['claude', 'Claude Code'], ['codex', 'Codex'], ['kimi', 'Kimi Code']], glmKeySaved: false, glmKeyFromEnvironment: false, mimoKeySaved: false, mimoKeyFromEnvironment: false, mimoEndpoint: 'token-plan-ams', mimoEndpoints: [{ id: 'token-plan-ams', url: 'https://token-plan-ams.xiaomimimo.com/anthropic', label: 'Token Plan · Europe cluster' }], secureStorageAvailable: false }); };
      });
      switch (command) {
    `) });
  });
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Agents', exact: true }).click(); await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  await expect(page.getByLabel('OpenCode executable', { exact: true })).toHaveCount(1);
  for (const summary of await page.locator('#settings-panel-providers details:not(.connection-card)>summary').all()) await summary.click();
}

test('provider connections preserve other drafts and edits made during a save', async ({ page }) => {
  const errors: string[] = []; page.on('pageerror', error => errors.push(error.message));
  await delayedConnections(page);
  await expect(page.locator('#settings-panel-providers')).toContainText('agy acp --process-per-session');
  const opencode = page.getByLabel('OpenCode executable', { exact: true });
  const antigravity = page.getByLabel('Antigravity ACP executable', { exact: true });
  await antigravity.fill('/draft/agy_acp_server.par');
  await page.evaluate(() => (window as any).releaseProviderConfiguration());
  await expect(opencode).toHaveValue('/installed/opencode');
  await expect(antigravity).toHaveValue('/draft/agy_acp_server.par');
  // Generated cards and the Claude form hydrate like the hand-written ones.
  await expect(page.getByLabel('Codex executable', { exact: true })).toHaveValue('/installed/codex');
  await expect(page.getByLabel('Kimi Code executable', { exact: true })).toHaveValue('/installed/kimi');
  await expect(page.getByLabel('Claude Code executable', { exact: true })).toHaveValue('/installed/claude');
  await opencode.fill('/opt//bin/opencode');
  const apply = page.locator('form[data-provider="opencode"]').getByRole('button', { name: 'Apply', exact: true });
  await apply.click();
  await expect(apply).toBeDisabled();
  await opencode.fill('/next//opencode');
  await page.waitForFunction(() => typeof (window as any).releaseProviderSave === 'function');
  await page.evaluate(() => (window as any).releaseProviderSave());
  await expect(apply).toBeEnabled();
  await expect(opencode).toHaveValue('/next//opencode');
  await expect(antigravity).toHaveValue('/draft/agy_acp_server.par');
  await apply.click();
  await expect(apply).toBeDisabled();
  await page.waitForFunction(() => typeof (window as any).releaseProviderSave === 'function');
  await page.evaluate(() => (window as any).releaseProviderSave());
  await expect(opencode).toHaveValue('/next/opencode');
  await expect(antigravity).toHaveValue('/draft/agy_acp_server.par');
  expect(errors).toEqual([]);
});

test('provider connections ignore a late initial configuration after a successful save', async ({ page }) => {
  await delayedConnections(page);
  const opencode = page.getByLabel('OpenCode executable', { exact: true });
  await opencode.fill('/new/opencode');
  const apply = page.locator('form[data-provider="opencode"]').getByRole('button', { name: 'Apply', exact: true });
  await apply.click();
  await expect(apply).toBeDisabled();
  await page.waitForFunction(() => typeof (window as any).releaseProviderSave === 'function');
  await page.evaluate(() => (window as any).releaseProviderSave());
  await expect(apply).toBeEnabled();
  await page.evaluate(() => (window as any).releaseProviderConfiguration());
  await expect(opencode).toHaveValue('/new/opencode');
});

test('provider connections are grouped in Providers and never accept secrets in browser preview', async ({ page }) => {
  const errors: string[] = []; page.on('pageerror', error => errors.push(error.message));
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Agents', exact: true }).click(); await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  const dialog = settings.getByRole('tabpanel', { name: 'Providers', exact: true });
  await expect(dialog.getByRole('heading', { name: 'Providers', exact: true })).toBeVisible();
  await expect(dialog.getByLabel('Z.ai API key', { exact: true })).toBeDisabled();
  await expect(dialog.locator('#glm-key-form').getByRole('button', { name: 'Save key', exact: true })).toBeDisabled();
  await expect(dialog.getByText('opencode auth login', { exact: true })).toBeVisible();
  await expect(dialog.getByRole('img', { name: 'How providers relate to agents', exact: true })).toHaveAttribute('data-tip', /the global environment variables are the one thing every harness gets/);
  // OpenCode models are chosen once, in Settings → Agents.
  await expect(dialog.getByRole('button', { name: 'Choose models', exact: true })).toHaveCount(0);
  await expect(dialog.getByText('agy', { exact: true })).toBeVisible();
  await expect(dialog.getByText('grok login', { exact: true })).toBeVisible();
  const paths = dialog.locator('details').filter({ has: page.getByLabel('Grok executable', { exact: true }) });
  await paths.last().locator('summary').click();
  await dialog.getByLabel('Grok executable', { exact: true }).fill('/tmp/my-grok');
  await paths.last().getByRole('button', { name: 'Apply', exact: true }).click();
  await expect(dialog.getByRole('status').last()).toContainText('desktop app');
  await settings.getByRole('button', { name: 'Back to the workspace', exact: true }).click();
  await expect(settings).toBeHidden();
  await expect(page.locator('.sidebar')).toBeVisible();
  expect(errors).toEqual([]);
});

test('every folded provider card says its state', async ({ page }) => {
  await page.goto('/');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await settings.getByRole('tab', { name: 'Providers', exact: true }).click();
  const cards = page.locator('#settings-panel-providers details.connection-card');
  await expect(cards.locator('#claude-connection .connection-state, .connection-state').first()).not.toBeEmpty();
  await expect(page.locator('#claude-connection .connection-state')).toHaveText(/\S/);
  const states = await cards.evaluateAll(list => list.map(card => [card.querySelector('h3')?.textContent?.trim(), card.querySelector('.connection-state')?.textContent ?? '', card.querySelector<HTMLElement>('.connection-state')?.dataset.tone ?? '']));
  expect(states.filter(([, text]) => !text)).toEqual([]);
  // Saved keys and sign-ins are success; nothing saved stays neutral.
  for (const [, text, tone] of states) {
    if (/^(Signed in|Key saved)$/.test(text!)) expect(tone).toBe('success');
    if (/^(No key|Not signed in|Not installed|Installed|None)$/.test(text!)) expect(tone).toBe('');
  }
});

test('the MiMo Token Plan card offers the documented clusters and keeps the key native-only', async ({ page }) => {
  const errors: string[] = []; page.on('pageerror', error => errors.push(error.message));
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Agents', exact: true }).click(); await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  const card = page.locator('.connection-card', { hasText: 'MiMo Token Plan' });
  await expect(card).toBeVisible();
  await expect(card.getByRole('link', { name: /Token Plan/ })).toHaveAttribute('href', 'https://platform.xiaomimimo.com/token-plan');
  const endpoint = card.getByLabel('Endpoint', { exact: true });
  await expect(endpoint.locator('option')).toHaveText(['Choose your cluster…', 'Token Plan · China cluster', 'Token Plan · Singapore cluster', 'Token Plan · Europe cluster', 'Pay-as-you-go API']);
  await expect(endpoint).toHaveValue('');
  await expect(card.locator('#mimo-endpoint-hint')).toContainText('Required before MiMo tasks can start');
  // The key lives in the platform store only; the preview never accepts one.
  await expect(card.getByLabel('MiMo API key', { exact: true })).toBeDisabled();
  await expect(card.getByRole('button', { name: 'Save key', exact: true })).toBeDisabled();
  await expect(card.locator('#mimo-key-status')).toContainText('MIMO_API_KEY');
  await endpoint.selectOption('token-plan-sgp');
  await expect(page.locator('#settings-page .connection-feedback')).toContainText('desktop app');
  expect(errors).toEqual([]);
});

test('the Alibaba Token Plan card shows the Singapore endpoint and keeps the key native-only', async ({ page }) => {
  const errors: string[] = []; page.on('pageerror', error => errors.push(error.message));
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Agents', exact: true }).click(); await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  const card = page.locator('.connection-card', { hasText: 'Alibaba Token Plan' });
  await expect(card).toBeVisible();
  await expect(card).toContainText('https://token-plan.ap-southeast-1.maas.aliyuncs.com/apps/anthropic');
  await expect(card).toContainText('401');
  await expect(card.getByRole('link', { name: /Token Plan setup/ })).toHaveAttribute('href', 'https://www.alibabacloud.com/help/en/model-studio/claude-code-token-plan');
  await expect(card.getByLabel('Alibaba Token Plan API key', { exact: true })).toBeDisabled();
  await expect(card.locator('#alibaba-key-status')).toContainText('ALIBABA_TOKEN_PLAN_API_KEY');
  expect(errors).toEqual([]);
});

test('a delayed configuration fills the saved MiMo cluster and its URL', async ({ page }) => {
  await delayedConnections(page);
  await page.evaluate(() => (window as any).releaseProviderConfiguration());
  const card = page.locator('.connection-card', { hasText: 'MiMo Token Plan' });
  await expect(card.getByLabel('Endpoint', { exact: true })).toHaveValue('token-plan-ams');
  await expect(card.locator('#mimo-endpoint-hint')).toHaveText('https://token-plan-ams.xiaomimimo.com/anthropic');
});

test('provider connections expose all harnesses and real GLM model names', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await page.getByRole('button', { name: /^Model: / }).click();
  const picker = page.getByRole('dialog', { name: 'Harness and model', exact: true });
  for (const name of ['OpenCode', 'GLM Coding Plan', 'Grok Build', 'MiMo Token Plan', 'GitHub Copilot CLI']) {
    const tab = picker.getByRole('tab', { name, exact: true });
    await tab.click();
    await expect(tab.getByText(name, { exact: true })).toBeVisible();
  }
  await expect(picker).not.toContainText('Antigravity'); // not installed in the preview
  await showHarness(page, 'glm');
  await expect(page.getByText('GLM-5.3', { exact: true }).first()).toBeVisible();
});

for (const providerId of ['claude', 'codex', 'kimi', 'opencode', 'glm', 'antigravity', 'grok', 'mimo', 'alibaba', 'pi', 'deepseek', 'commandcode', 'cline', 'kilo', 'goose', 'qwen', 'letta', 'fx', 'omp', 'github-copilot', 'muse', 'devin', 'zcode', 'hermes', 'cursor']) {
  test(`provider connections start ${providerId} tasks with Full access and retain explicit restrictions when switching`, async ({ page }) => {
    await page.addInitScript(provider => localStorage.setItem('pandacode.provider', provider), providerId);
    await page.route('**/src/preview.ts*', async route => {
      const response = await route.fetch();
      const source = await response.text();
      await route.fulfill({response, body: source.replace(/switch\s*\(command\)\s*\{/, `
        window.__approvalPreview = invoke;
        if (command === 'list_providers') return structuredClone(providers.map(provider => ({...provider, installed:true})));
        switch (command) {`)});
    });
    await page.goto('/');
    const permissions = page.locator('#mode-picker-trigger');
    // An already saved task retains its approval setting.
    await expect(permissions).toHaveText('Standard');
    await page.locator('.new-task-button').click();
    await expect(permissions).toHaveText('Full access');
    const readTask = () => page.evaluate(async () => {
      const sessionId = (document.querySelector('#prompt') as HTMLElement).dataset.sessionId;
      return (window as any).__approvalPreview('get_task', {sessionId});
    });
    await expect.poll(readTask).toMatchObject({provider:providerId, mode:'full'});
    await permissions.click();
    await page.getByRole('dialog', {name:'Permissions',exact:true}).getByRole('menuitemradio', {name:providerId === 'codex' ? 'Read only' : 'Plan mode',exact:true}).click();
    await expect.poll(readTask).toMatchObject({mode:'plan'});
    await page.getByRole('button', { name: /^Model: / }).click();
    const next = providerId === 'codex' ? 'claude' : 'codex';
    await pickModel(page, next, next === 'codex' ? 'gpt-6-astra' : 'sonnet');
    await expect.poll(readTask).toMatchObject({provider:next, mode:'plan'});
    await expect(permissions).toHaveText(next === 'codex' ? 'Read only' : 'Plan mode');
    await page.locator('.new-task-button').click();
    await expect(permissions).toHaveText('Full access');
    await expect.poll(readTask).toMatchObject({provider:next, mode:'full'});
  });
}

test('GitHub Copilot CLI has CLI sign-in guidance, a path override, Default model, and advertised modes', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.provider', 'github-copilot'));
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await page.locator('.new-task-button').click();
  await expect(page.locator('.conversation-pane')).toHaveClass(/new-task-page/);
  await expect(page.locator('#model-picker-trigger .provider-logo[data-provider="github-copilot"]')).toBeVisible();
  await page.locator('#mode-picker-trigger').click();
  const modes = page.getByRole('dialog', { name: 'Permissions', exact: true }).getByRole('menuitemradio');
  await expect(modes).toHaveCount(3);
  await expect(modes.filter({ hasText: 'Accept edits' })).toHaveCount(0);
  await expect(modes.filter({ hasText: 'Plan mode' })).toHaveCount(1);
  await page.keyboard.press('Escape');
  const model = page.getByRole('button', { name: /^Model: / });
  await model.click();
  const picker = page.getByRole('dialog', { name: 'Harness and model', exact: true });
  await showHarness(page, 'github-copilot');
  const copilot = picker.locator('.model-menu-option[data-provider="github-copilot"][data-model="default"]');
  await expect(copilot).toContainText('Default');
  await page.getByRole('combobox', { name: 'Search models and harnesses', exact: true }).fill('custom-copilot-model');
  await expect(picker.locator('.model-menu-option[data-provider="github-copilot"][data-model="custom-copilot-model"]')).toHaveCount(0);
  await page.getByRole('combobox', { name: 'Search models and harnesses', exact: true }).fill('');
  await showHarness(page, 'github-copilot');
  await expect(copilot).toBeVisible();
  await copilot.click();
  await expect(model.locator('.provider-logo[data-provider="github-copilot"]')).toBeVisible();
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click(); await settings.getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  const card = page.locator('.connection-card').filter({ has: page.getByRole('heading', { name: 'GitHub Copilot CLI', exact: false }) });
  await expect(card).toContainText('copilot login');
  await expect(card.getByRole('link', { name: 'Install and sign in' })).toHaveAttribute('href', 'https://docs.github.com/en/copilot/how-tos/set-up/install-copilot-cli');
  await card.locator('details.connection-path > summary').click();
  await expect(card.getByLabel('GitHub Copilot CLI executable', { exact: true })).toBeVisible();
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await expect(settings.locator('.provider-diagnostic[data-provider="github-copilot"]')).toContainText('GitHub Copilot CLI 1.0.82');
  await settings.getByRole('button', { name: 'Default agent for new tasks', exact: true }).click();
  const defaultMenu = page.getByRole('dialog', { name: 'Default agent', exact: true });
  await defaultMenu.getByRole('menuitemradio', { name: 'GitHub Copilot CLI', exact: true }).click();
  await expect(settings.getByRole('button', { name: 'Default agent for new tasks', exact: true })).toContainText('GitHub Copilot CLI');
});

test('Devin CLI lists its models with their own thinking levels, Devin modes, and CLI sign-in guidance', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.provider', 'devin'));
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await page.locator('.new-task-button').click();
  await expect(page.locator('#model-picker-trigger .provider-logo[data-provider="devin"]')).toBeVisible();
  // Devin's Code mode already accepts edits, so Accept edits is not a separate choice.
  await page.locator('#mode-picker-trigger').click();
  const modes = page.getByRole('dialog', { name: 'Permissions', exact: true }).getByRole('menuitemradio');
  await expect(modes).toHaveCount(3);
  await expect(modes.filter({ hasText: 'Accept edits' })).toHaveCount(0);
  await expect(modes.filter({ hasText: 'Plan mode' })).toContainText('edits wait until you approve the plan');
  await page.keyboard.press('Escape');

  const model = page.getByRole('button', { name: /^Model: / });
  const search = page.getByRole('combobox', { name: 'Search models and harnesses', exact: true });
  const picker = page.getByRole('dialog', { name: 'Harness and model', exact: true });
  const group = picker;
  await model.click();
  await showHarness(page, 'devin');
  // The whole catalog is listed (#645); search narrows it, and custom IDs are not offered.
  await expect(group.locator('.model-menu-option[data-model="adaptive"]')).toBeVisible();
  await expect(group.locator('.model-menu-option[data-model^="fusion-"]')).toHaveCount(1);
  await search.fill('fusion');
  await expect(group.locator('.model-menu-option[data-model="fusion-claude-opus-5-5-medium-sidekick-swe-2-medium"]')).toBeVisible();
  await search.fill('custom-devin-model');
  await expect(picker.locator('.model-menu-option[data-provider="devin"][data-model="custom-devin-model"]')).toHaveCount(0);
  await search.fill('');
  await showHarness(page, 'devin');
  await group.locator('.model-menu-option[data-model="claude-opus-5-5-medium"]').click();
  await expect(model).toContainText('Claude Opus 5.5');

  // Each model carries its own thinking levels.
  await model.click();
  const checkEffort = async (name: string, count: number) => {
    const button = picker.getByRole('button', { name: `Effort for ${name}, Default`, exact: true });
    await button.click();
    const list = picker.getByRole('listbox', { name: `Effort for ${name}`, exact: true });
    await expect(list.getByRole('option')).toHaveCount(count);
    await button.click();
  };
  await checkEffort('Claude Opus 5.5', 6);
  await search.fill('glm');
  await expect(group.locator('.model-menu-option[data-model="glm-5-2"]')).toHaveAttribute('title', 'Text only');
  await group.locator('.model-menu-option[data-model="glm-5-2"]').click();
  await model.click();
  await checkEffort('GLM-5.2 High', 4);
  await page.keyboard.press('Escape');

  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click(); await settings.getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  const card = page.locator('.connection-card').filter({ has: page.getByRole('heading', { name: 'Devin CLI', exact: false }) });
  await expect(card).toContainText('devin auth login');
  await expect(card.getByRole('link', { name: 'Install and sign in' })).toHaveAttribute('href', 'https://docs.devin.ai/cli');
  await card.locator('details.connection-path > summary').click();
  await expect(card.getByLabel('Devin executable', { exact: true })).toBeVisible();
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await expect(settings.locator('.provider-diagnostic[data-provider="devin"]')).toContainText('devin 3000.11.216');
});

test('GitHub Copilot model discovery does not crash the picker in an existing chat', async ({ page }) => {
  const errors: string[] = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.goto('/');
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant');
  await page.getByRole('button', { name: /^Model: / }).click();
  const picker = page.getByRole('dialog', { name: 'Harness and model', exact: true });
  await expect(picker).toBeVisible();
  await showHarness(page, 'github-copilot');
  const copilot = picker.locator('.model-menu-option[data-provider="github-copilot"][data-model="default"]');
  await expect(copilot).toContainText('Default');
  await expect.poll(() => errors).toEqual([]);
});

test('Pi offers four approval modes with Accept edits', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.provider', 'pi'));
  await page.goto('/');
  await page.locator('.new-task-button').click();
  const items = page.getByRole('dialog', { name: 'Permissions', exact: true }).getByRole('menuitemradio');
  // A composer redraw while the app starts cancels a menu just opened, so try again until one stays.
  await expect(async () => {
    if (!await items.count()) await page.locator('#mode-picker-trigger').click();
    await expect(items).toHaveCount(4, { timeout: 1000 });
  }).toPass();
  await expect(items.filter({ hasText: 'Accept edits' })).toHaveCount(1);
});

test('settings organization supports Pi models and executable settings', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  await page.locator('.new-task-button').click();
  const trigger = page.getByRole('button', { name: /^Model: / });
  await trigger.click();
  const picker = page.getByRole('dialog', { name: 'Harness and model', exact: true });
  await showHarness(page, 'pi');
  const pi = picker.locator('.model-menu-option[data-provider="pi"]');
  await pi.first().click();
  await expect(trigger.locator('[data-provider="pi"]')).toBeVisible();
  await trigger.click();
  await expect(picker.locator('.model-menu-option[data-provider="pi"]').filter({ hasText: 'Claude Sonnet 4.5' })).toContainText('200K');
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Agents', exact: true }).click(); await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  const card = page.locator('.connection-card').filter({ has: page.getByRole('heading', { name: 'Pi', exact: true }) });
  await expect(card.getByRole('link', { name: 'Install Pi' })).toHaveAttribute('href', 'https://github.com/earendil-works/pi');
  await card.locator('details.connection-path > summary').click();
  await expect(card.getByLabel('Pi executable', { exact: true })).toBeVisible();
});

test('DeepSeek has a key card, four approval modes and effort levels', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.provider', 'deepseek'));
  await page.goto('/');
  await page.locator('.new-task-button').click();
  const items = page.getByRole('dialog', { name: 'Permissions', exact: true }).getByRole('menuitemradio');
  // A composer redraw while the app starts cancels a menu just opened, so try again until one stays.
  await expect(async () => {
    if (!await items.count()) await page.locator('#mode-picker-trigger').click();
    await expect(items).toHaveCount(4, { timeout: 1000 });
  }).toPass();
  await expect(items.filter({ hasText: 'Accept edits' })).toHaveCount(1);
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Agents', exact: true }).click(); await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  const card = page.locator('.connection-card').filter({ has: page.getByRole('heading', { name: 'DeepSeek', exact: false }) });
  await expect(card.getByRole('link', { name: 'Get an API key' })).toHaveAttribute('href', 'https://platform.deepseek.com/api_keys');
  await expect(card.getByLabel('DeepSeek API key', { exact: true })).toHaveAttribute('type', 'password');
  await card.locator('details.connection-path > summary').click();
  await expect(card.getByLabel('DeepSeek executable', { exact: true })).toBeVisible();
});

test('Command Code has a key card, four approval modes and its own model list', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.provider', 'commandcode'));
  await page.goto('/');
  await page.locator('.new-task-button').click();
  const items = page.getByRole('dialog', { name: 'Permissions', exact: true }).getByRole('menuitemradio');
  // A composer redraw while the app starts cancels a menu just opened, so try again until one stays.
  await expect(async () => {
    if (!await items.count()) await page.locator('#mode-picker-trigger').click();
    await expect(items).toHaveCount(4, { timeout: 1000 });
  }).toPass();
  await expect(items.filter({ hasText: 'Accept edits' })).toHaveCount(1);
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Agents', exact: true }).click(); await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  const card = page.locator('.connection-card').filter({ has: page.getByRole('heading', { name: 'Command Code', exact: false }) });
  await expect(card.getByRole('link', { name: 'Command Code docs' })).toHaveAttribute('href', 'https://commandcode.ai/docs/acp');
  await expect(card.getByLabel('Command Code API key', { exact: true })).toHaveAttribute('type', 'password');
  await card.locator('details.connection-path > summary').click();
  await expect(card.getByLabel('Command Code executable', { exact: true })).toBeVisible();
});

test('Cline has a sign-in card, four approval modes and thinking levels', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.defaultProvider', 'cline');
    localStorage.setItem('pandacode.provider', 'cline');
  });
  await page.goto('/');
  await page.locator('.new-task-button').click();
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  const items = page.getByRole('dialog', { name: 'Permissions', exact: true }).getByRole('menuitemradio');
  // A composer redraw while the app starts cancels a menu just opened, so try again until one stays.
  await expect(async () => {
    if (!await items.count()) await page.locator('#mode-picker-trigger').click();
    await expect(items).toHaveCount(4, { timeout: 1000 });
  }).toPass();
  await expect(items.filter({ hasText: 'Accept edits' })).toHaveCount(1);
  await expect(items.filter({ hasText: 'Plan mode' })).toHaveCount(1);
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Agents', exact: true }).click(); await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  const card = page.locator('.connection-card').filter({ has: page.getByRole('heading', { name: 'Cline', exact: false }) });
  await expect(card).toContainText('cline auth');
  await expect(card.getByRole('link', { name: 'Cline CLI docs' })).toHaveAttribute('href', 'https://docs.cline.bot/usage/cli-overview');
  await expect(card.getByRole('link', { name: 'ACP details' })).toHaveAttribute('href', 'https://docs.cline.bot/usage/acp');
  await expect(card.getByRole('link', { name: 'TUI docs' })).toHaveAttribute('href', 'https://docs.cline.bot/usage/tui');
  await card.locator('details.connection-path > summary').click();
  await expect(card.getByLabel('Cline executable', { exact: true })).toBeVisible();
});

test('Hermes Agent has an install card, four approval modes, and executable settings', async ({ page }) => {
  await page.addInitScript(() => {
    localStorage.setItem('pandacode.defaultProvider', 'hermes');
    localStorage.setItem('pandacode.provider', 'hermes');
  });
  await page.goto('/');
  await page.locator('.new-task-button').click();
  await expect(page.locator('.new-task-welcome')).toBeVisible();
  const items = page.getByRole('dialog', { name: 'Permissions', exact: true }).getByRole('menuitemradio');
  // A composer redraw while the app starts cancels a menu just opened, so try again until one stays.
  await expect(async () => {
    if (!await items.count()) await page.locator('#mode-picker-trigger').click();
    await expect(items).toHaveCount(4, { timeout: 1000 });
  }).toPass();
  await expect(items.filter({ hasText: 'Accept edits' })).toHaveCount(1);
  await expect(items.filter({ hasText: 'Plan mode' })).toHaveCount(1);
  await page.keyboard.press('Escape');
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Agents', exact: true }).click(); await page.getByRole('region', { name: 'Settings', exact: true }).getByRole('tab', { name: 'Providers', exact: true }).click(); await page.locator('#settings-panel-providers details.connection-card').first().waitFor(); for (const s of await page.locator('#settings-panel-providers details.connection-card>summary').all()) await s.click();
  const card = page.locator('.connection-card').filter({ has: page.getByRole('heading', { name: 'Hermes Agent', exact: false }) });
  await expect(card).toContainText('hermes acp');
  await expect(card.getByRole('link', { name: 'Hermes docs' })).toHaveAttribute('href', 'https://hermes-agent.org');
  await expect(card.getByRole('link', { name: 'GitHub repository' })).toHaveAttribute('href', 'https://github.com/NousResearch/hermes-agent');
  await card.locator('details.connection-path > summary').click();
  await expect(card.getByLabel('Hermes Agent executable', { exact: true })).toBeVisible();
});


test('picker visibility is independent for Claude Code and the key-based plans and survives reload', async ({ page }) => {
  const open = async () => {
    await page.getByRole('button', { name: 'Settings', exact: true }).click();
    await page.getByRole('tab', { name: 'Agents', exact: true }).click();
    await page.getByRole('tab', { name: 'Providers', exact: true }).click();
    for (const provider of ['claude', 'glm', 'mimo', 'alibaba']) {
      await page.locator(`details.connection-card:has(#model-picker-show-${provider}) > summary`).click();
    }
  };
  const show = (provider: string) => page.getByRole('switch', { name: 'Show in model picker' }).and(page.locator(`#model-picker-show-${provider}`));
  await page.goto('/');
  await open();
  for (const provider of ['claude', 'glm', 'mimo', 'alibaba']) await expect(show(provider)).toBeChecked();
  await show('glm').uncheck();
  await show('alibaba').uncheck();
  await expect(show('claude')).toBeChecked();
  await expect(show('mimo')).toBeChecked();
  await page.reload();
  await open();
  await expect(show('glm')).not.toBeChecked();
  await expect(show('alibaba')).not.toBeChecked();
  await show('glm').check();
  await expect(show('alibaba')).not.toBeChecked();
});
