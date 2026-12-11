import { expect, test, type Locator, type Page } from '@playwright/test';
import type { LocalModelsOverview, LocalMonitorSnapshot } from '../src/local-models-types';
import type { ProviderModel } from '../src/types';

const mlxCoder = 'local-mlx/mlx-community/Qwen3-Coder-30B-A3B-Instruct-4bit';
const mlxDevstral = 'local-mlx/mlx-community/Devstral-Small-2505-4bit';
const ollamaCoder = 'local-ollama/qwen3-coder:30b';
const ollamaSmall = 'local-ollama/qwen2.5-coder:7b';
const largeModel = 'local-ollama/gpt-oss:120b';
const cloudModel = 'local-ollama/gpt-oss:120b-cloud';
const mlx32B = 'local-mlx/mlx-community/Qwen2.5-Coder-32B-Instruct-4bit';
const discoveredMlx = 'local-mlx/mlx-community/Qwen2.5-Coder-7B-Instruct-4bit';
const ollamaNext = 'local-ollama/qwen3-coder-next';
const mlxNext = 'local-mlx/mlx-community/Qwen3-Coder-Next-4bit';
const mlxSmall2 = 'local-mlx/mlx-community/Devstral-Small-2-24B-Instruct-2512-4bit';
const mlxGemma = 'local-mlx/mlx-community/gemma-3-27b-it-4bit';

const settings = (page: Page) => page.getByRole('region', { name: 'Settings', exact: true });
const model = (page: Page, id: string) => page.locator(`[data-model-id="${id}"]`);
const models = (page: Page) => page.getByRole('list', { name: 'Models', exact: true });
const composerPicker = (page: Page) => page.getByRole('dialog', { name: 'Harness and model', exact: true });
const monitorTrigger = (page: Page) => page.locator('.workspace-header .local-hud-trigger');
const monitorPopover = (page: Page) => page.getByRole('dialog', { name: 'Local Models telemetry', exact: true });

async function openLocalModels(page: Page) {
  const region = settings(page);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await region.getByRole('tab', { name: 'Local Models', exact: true }).click();
  const panel = region.getByRole('tabpanel', { name: 'Local Models', exact: true });
  await expect(panel.getByRole('region', { name: 'System and telemetry' })).toContainText('Apple M4 Max');
  return panel;
}

async function enableHeaderMonitor(page: Page) {
  const panel = await openLocalModels(page);
  const toggle = panel.getByRole('switch', { name: 'Show HUD in header' });
  await expect(toggle).not.toBeChecked();
  await toggle.click();
  await expect(toggle).toBeChecked();
  await settings(page).getByRole('button', { name: 'Back to the workspace' }).click();
  const trigger = monitorTrigger(page);
  await expect(trigger).toHaveAccessibleName('Local models monitor');
  await expect(trigger).toHaveAttribute('title', '68.4 tok/s est.');
  return trigger;
}

async function hoverHeaderMonitor(page: Page) {
  const trigger = await enableHeaderMonitor(page);
  await trigger.hover();
  await expect(trigger).toHaveAttribute('aria-expanded', 'true');
  await expect(monitorPopover(page)).toBeVisible();
}

async function previewSnapshot(page: Page): Promise<LocalMonitorSnapshot> {
  return page.evaluate(async () => {
    const bridgePath = '/src/bridge.ts';
    const { call } = await import(bridgePath);
    return await call('local_monitor_snapshot');
  });
}

async function pushMonitorSnapshot(page: Page, snapshot: LocalMonitorSnapshot) {
  await page.evaluate(next => {
    const monitor: Window & { __localMonitorPush?: (snapshot: LocalMonitorSnapshot) => void } = window;
    if (!monitor.__localMonitorPush) throw new Error('The local monitor preview is not ready.');
    monitor.__localMonitorPush(next);
  }, snapshot);
}

function withMonitorPreferences(snapshot: LocalMonitorSnapshot, patch: Partial<LocalMonitorSnapshot['preferences']>): LocalMonitorSnapshot {
  const revision = (snapshot.preferencesRevision ?? snapshot.preferences.revision ?? 0) + 1;
  return { ...snapshot, preferencesRevision: revision, preferences: { ...snapshot.preferences, ...patch, revision } };
}

type LocalPreview = Window & {
  __previewEmit: (event: string, payload: unknown) => void;
  __localTest: {
    overviews: number;
    calls: { command: string; args?: Record<string, unknown> }[];
    holdApproval?: boolean;
    releaseApproval?: () => void;
    localCatalog?: ProviderModel[];
    overviewPreferences?: LocalMonitorSnapshot['preferences'];
    officeOffline?: boolean;
    rejectDefault?: boolean;
  };
};

async function observeLocalCommands(page: Page, seed = '') {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const entry = /async function invoke\(command, args\) \{/;
    expect(source).toMatch(entry);
    const body = source.replace(entry, `$&
      const trace = window.__localTest ??= { overviews: 0, calls: [] };
      trace.calls.push({ command, args: structuredClone(args) });
      if (command === 'local_models_set_default' && trace.rejectDefault) throw new Error('Could not save the default local model.');
      if (command === 'local_models_overview') {
        const result = await invokeLocalModels(command, args, emit);
        if (trace.overviewPreferences) result.monitorPreferences = trace.overviewPreferences;
        if (trace.officeOffline) result.hosts = result.hosts.map(host => host.id === 'office-studio'
          ? { ...host, reachable: false, lastError: 'Connection refused' } : host);
        setTimeout(() => { trace.overviews++; }, 0);
        return result;
      }
      if (command === 'list_provider_models' && args.provider === 'local' && trace.localCatalog) return trace.localCatalog;
      if (command === 'respond_approval' && trace.holdApproval) {
        trace.holdApproval = false;
        await new Promise(resolve => { trace.releaseApproval = resolve; });
      }
    `) + `\n${seed}\n`;
    await route.fulfill({ response, body });
  });
}

const localCalls = (page: Page, command: string) => page.evaluate(command =>
  (window as unknown as LocalPreview).__localTest.calls.filter(call => call.command === command), command);

async function scrollApprovalContinuously(detail: Locator) {
  await detail.evaluate(async element => {
    const step = Math.floor(element.clientHeight / 2);
    const end = element.scrollHeight - element.clientHeight;
    for (let offset = element.scrollTop; offset < end; offset += step) {
      const scrolled = new Promise<void>(resolve => element.addEventListener('scroll', () => resolve(), { once: true }));
      element.scrollTop = Math.min(offset + step, end);
      await scrolled;
    }
  });
}

async function emitLocalApprovals(page: Page, first: number, count: number, text?: string) {
  const prompt = page.getByRole('textbox', { name: 'Message your coding agent' });
  await expect(prompt).toBeEnabled();
  await prompt.evaluate((element, { first, count, text }) => {
    const browser: Window & { __previewEmit?: (event: string, payload: unknown) => void } = window;
    const sessionId = element.getAttribute('data-session-id');
    if (!browser.__previewEmit || !sessionId) throw new Error('The preview thread is not ready.');
    for (let index = first; index < first + count; index++) {
      browser.__previewEmit('agent-event', {
        sessionId, kind: 'approval', requestId: `short-window-${index}`,
        text: text ?? `Allow local agent to run: printf '${index}'\ncwd: /workspace/example`,
      });
    }
  }, { first, count, text });
}

test.describe('Local Models', () => {
  test('shows hardware and catalog, and sorts by popularity, trending, and speed', async ({ page }) => {
    await page.goto('/');
    const panel = await openLocalModels(page);
    const system = panel.getByRole('region', { name: 'System and telemetry' });
    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const catalog = panel.getByRole('region', { name: 'Model catalog' });
    await expect(endpoints.getByRole('heading', { name: 'Local & LAN Endpoints' })).toBeVisible();
    await expect(endpoints.getByRole('button', { name: 'Connect LAN computer' })).toBeVisible();
    await expect(catalog.getByRole('heading', { name: 'Model Catalog' })).toBeVisible();
    expect((await endpoints.boundingBox())!.y).toBeLessThan((await catalog.boundingBox())!.y);
    await expect(system.getByText('Apple M4 Max', { exact: true })).toBeVisible();
    expect((await previewSnapshot(page)).hardware.gpuVramUsedBytes).toBeNull();
    await expect(system.getByText('Apple M4 Max GPU · 48 GB Metal GPU budget', { exact: true })).toBeVisible();
    await expect(system.getByText(/\bVRAM\b/)).toHaveCount(0);
    const memory = system.getByRole('meter', { name: 'Unified memory' });
    await expect(memory).toHaveAttribute('aria-valuenow', '41');
    await expect(memory).toHaveAttribute('aria-valuetext', '26.4 GB / 64 GB');
    await expect(system.getByText('MLX · Running · 0.28.3')).toBeVisible();
    await expect(system.getByText('Ollama · Running · 0.12.3')).toBeVisible();
    await expect(system.getByRole('button', { name: 'Pin Monitor', exact: true })).toBeEnabled();

    const sort = panel.getByRole('combobox', { name: 'Sort models' });
    const rows = models(page).getByRole('listitem');
    await expect(sort).toHaveValue('popular');
    await expect(rows).toHaveCount(19);
    await expect(rows.nth(0)).toHaveAttribute('data-model-id', mlxCoder);
    await expect(rows.nth(1)).toHaveAttribute('data-model-id', ollamaCoder);
    await expect(model(page, mlxDevstral).getByRole('button', { name: 'Install', exact: true })).toBeEnabled();
    await expect(model(page, ollamaCoder).getByRole('button', { name: 'Install', exact: true })).toBeEnabled();
    await expect(model(page, ollamaNext).getByText('Qwen3-Coder-Next', { exact: true })).toBeVisible();
    await expect(model(page, 'local-ollama/devstral-small-2:24b').getByText('Devstral Small 2', { exact: true })).toBeVisible();
    await expect(model(page, mlxNext).getByText('Qwen3-Coder-Next', { exact: true })).toBeVisible();
    await expect(model(page, mlxSmall2).getByText('Devstral Small 2', { exact: true })).toBeVisible();
    const leadingRows = () => rows.evaluateAll(items => items.slice(0, 2).map(row => row.getAttribute('data-model-id')));
    const popular = await leadingRows();

    await sort.selectOption('trending');
    await expect.poll(leadingRows).toEqual([mlxNext, ollamaNext]);
    expect(await leadingRows()).not.toEqual(popular);
    await expect(model(page, mlxNext).locator('.lm-rank')).toHaveText('Trending');
    await expect(model(page, mlx32B).locator('.lm-rank')).toHaveText('Popular');
    await sort.selectOption('fastest');
    await expect.poll(() => rows.evaluateAll(items => items.slice(0, 5).map(row => row.getAttribute('data-model-id'))))
      .toEqual([ollamaNext, mlxNext, mlxCoder, ollamaCoder, ollamaSmall]);
    await expect(model(page, 'office-studio/qwen3-coder:30b')).toHaveCount(0);
    await expect(rows.last()).toHaveAttribute('data-model-id', largeModel);
    const speedNotice = catalog.locator('[data-lm-speed-notice]');
    await expect(speedNotice).toBeHidden();
    await sort.selectOption('popular');
    await panel.getByRole('textbox', { name: 'Search models' }).fill('gpt-oss:120b');
    await expect(rows).toHaveCount(2);
    await expect(rows.first()).toHaveAttribute('data-model-id', largeModel);
    await expect(rows.last()).toHaveAttribute('data-model-id', cloudModel);
    await sort.selectOption({ label: 'Fastest for this system' });
    await expect(speedNotice).toHaveText("Speed estimates aren't available for these models — ordered by popularity");
    await expect(speedNotice).toBeVisible();
    await expect(rows.first()).toHaveAttribute('data-model-id', largeModel);
    await expect(rows.last()).toHaveAttribute('data-model-id', cloudModel);
  });

  test('refreshes MLX trending and download rankings while preserving Ollama rankings', async ({ page }) => {
    await page.goto('/');
    const panel = await openLocalModels(page);
    const catalog = panel.getByRole('region', { name: 'Model catalog' });
    const tabs = catalog.getByRole('group', { name: 'Model catalog views' });
    const all = tabs.getByRole('button', { name: /^All / });
    const mlx = tabs.getByRole('button', { name: /^MLX / });
    const ollama = tabs.getByRole('button', { name: /^Ollama / });
    const rows = models(page).getByRole('listitem');
    const sort = catalog.getByRole('combobox', { name: 'Sort models' });
    const ollamaRanks = () => rows.evaluateAll(items => items.map(row => [
      row.getAttribute('data-model-id'), row.querySelector('.lm-rank')?.textContent,
    ]));

    await sort.selectOption('trending');
    await ollama.click();
    await expect(rows.first()).toHaveAttribute('data-model-id', ollamaNext);
    const before = await ollamaRanks();
    await mlx.click();
    await expect(rows.first()).toHaveAttribute('data-model-id', mlxNext);
    const refresh = catalog.getByRole('button', { name: 'Refresh MLX trending', exact: true });
    await expect(refresh).toHaveAttribute('title', 'Refresh live MLX trending & download ranks from Hugging Face');
    const notice = catalog.locator('[data-lm-notice]');
    const sourceNote = 'Preview rankings simulate Hugging Face MLX metadata. Ollama uses bundled rankings.';
    const firstFetchedAt = Date.UTC(2026, 10, 1, 12);
    await page.clock.setFixedTime(firstFetchedAt);
    await refresh.click();
    await expect(notice).toHaveText(`Updated 8 models. ${sourceNote}`);
    await expect(rows.first()).toHaveAttribute('data-model-id', mlxNext);
    await expect(model(page, mlxCoder).locator('.lm-rank')).toHaveText('Popular');
    await sort.selectOption('popular');
    await expect(rows.first()).toHaveAttribute('data-model-id', mlxGemma);
    await expect(rows.nth(1)).toHaveAttribute('data-model-id', mlxDevstral);
    await all.click();
    await expect.poll(() => rows.evaluateAll(items => items.slice(0, 6).map(row => row.getAttribute('data-model-id')))).toEqual([
      mlxGemma, ollamaCoder, 'local-ollama/qwen2.5-coder:32b',
      mlxDevstral, ollamaSmall, mlx32B,
    ]);
    await mlx.click();

    // The first fixture model's live score is below the badge threshold even before it expires.
    const mlxRanking = (id: string) => page.evaluate(async id => {
      const bridgePath = '/src/bridge.ts';
      const { call } = await import(bridgePath);
      const overview: LocalModelsOverview = await call('local_models_overview');
      const { trendingScore, downloadsCount } = overview.models.find(model => model.id === id)!;
      return { trendingScore, downloadsCount };
    }, id);
    const firstRefresh = await mlxRanking(mlxCoder);
    expect(firstRefresh.trendingScore).toBeGreaterThan(0);
    expect(firstRefresh.downloadsCount).toBeGreaterThan(0);
    await sort.selectOption('trending');
    await page.clock.setFixedTime(firstFetchedAt + 60_000);
    await refresh.click();
    await expect(notice).toHaveText(`Updated 7 models. Simulated Hugging Face metadata was unavailable for 1 MLX model. ${sourceNote}`);
    await expect(catalog.getByRole('button', { name: 'Retry' })).toBeHidden();
    const partial = await mlxRanking(mlxCoder);
    expect(partial.downloadsCount).toBe(firstRefresh.downloadsCount);
    expect(partial.trendingScore).toBeCloseTo(100 * 61 / 97);
    await expect(rows.last()).toHaveAttribute('data-model-id', mlxCoder);
    await expect(model(page, mlxCoder).locator('.lm-rank')).toHaveText('Popular');

    const day = 24 * 60 * 60 * 1000;
    await page.clock.setFixedTime(firstFetchedAt + day);
    expect(await mlxRanking(mlxCoder)).toEqual(partial);
    await page.clock.setFixedTime(firstFetchedAt + day + 1);
    expect(await mlxRanking(mlxCoder)).toEqual({ ...partial, trendingScore: 0 });
    expect((await mlxRanking(mlxNext)).trendingScore).toBe(100);

    await ollama.click();
    expect(await ollamaRanks()).toEqual(before);
  });

  test('installs a newly discovered MLX trending model with one click', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/');
    const panel = await openLocalModels(page);
    const row = model(page, discoveredMlx);
    await expect(row).toHaveCount(0);
    await panel.getByRole('button', { name: 'Refresh MLX trending', exact: true }).click();
    await expect(row.getByText('Qwen2.5-Coder 7B (MLX)', { exact: true })).toBeVisible();
    await expect(row.locator('.lm-rank')).toHaveText('Trending');
    await row.getByRole('button', { name: 'Install', exact: true }).click();
    await expect(row.getByRole('progressbar')).toBeVisible();
    await expect(row.getByRole('button', { name: 'Use', exact: true })).toBeEnabled();
    expect(await localCalls(page, 'local_models_install')).toEqual([
      expect.objectContaining({ args: expect.objectContaining({ modelId: discoveredMlx, hostId: 'local-mlx', runtime: 'mlx' }) }),
    ]);
  });

  test('increments the built-in MLX installed count when Devstral Small 2 is installed', async ({ page }) => {
    await page.goto('/');
    const panel = await openLocalModels(page);
    const installedCount = async () => (await previewSnapshot(page)).hosts.find(host => host.id === 'local-mlx')?.installedModelCount;
    expect(await installedCount()).toBe(2);
    await panel.getByRole('button', { name: /^MLX / }).click();
    const row = model(page, mlxSmall2);
    await row.getByRole('button', { name: 'Install', exact: true }).click();
    await expect(row.getByRole('button', { name: 'Use', exact: true })).toBeEnabled();
    expect(await installedCount()).toBe(3);
  });

  test('shows compatibility tiers and combines runtime, installation, tag, and search filters', async ({ page }) => {
    await page.goto('/');
    const panel = await openLocalModels(page);
    for (const [id, label, tone, size] of [
      [ollamaSmall, 'Great', 'success', '7 GB'],
      [mlxCoder, 'Good', 'info', '23 GB'],
      ['local-ollama/llama3.3:70b', 'Tight fit', 'warn', '49 GB'],
      [largeModel, 'Incompatible', 'danger', '74 GB'],
    ]) {
      const row = model(page, id);
      const badge = row.locator(`.lm-compat-${tone}`);
      await expect(badge).toHaveText(tone === 'danger' ? label : new RegExp(`^${label} · ~[\\d.]+ tok/s$`));
      await expect(badge).toHaveAttribute('title', new RegExp(`Estimated memory: ${size}`));
      await expect(row.getByText(`${size} estimated memory`, { exact: true })).toBeVisible();
    }
    await expect(model(page, largeModel).getByRole('button', { name: 'Install', exact: true })).toBeDisabled();

    const tabs = panel.getByRole('group', { name: 'Model catalog views' });
    const rows = models(page).getByRole('listitem');
    const all = tabs.getByRole('button', { name: /^All / });
    await expect(all).toHaveAttribute('aria-pressed', 'true');
    await tabs.getByRole('button', { name: /^MLX / }).click();
    await expect(rows).toHaveCount(7);
    await expect(model(page, mlxDevstral)).toBeVisible();
    await expect(model(page, ollamaCoder)).toHaveCount(0);
    await tabs.getByRole('button', { name: /^Ollama / }).click();
    await expect(rows).toHaveCount(12);
    await expect(model(page, ollamaCoder)).toBeVisible();
    await expect(model(page, mlxDevstral)).toHaveCount(0);
    await tabs.getByRole('button', { name: /^Installed / }).click();
    await expect(rows).toHaveCount(4);
    await expect(models(page).getByRole('button', { name: 'Use', exact: true })).toHaveCount(3);
    const active = model(page, mlxCoder);
    await expect(active.getByText('Active', { exact: true })).toBeVisible();
    await expect(active.getByRole('button', { name: /^(In use|Use)$/ })).toHaveCount(0);
    await expect(models(page).getByRole('button', { name: 'Install', exact: true })).toHaveCount(0);

    await all.click();
    const compatible = panel.getByRole('button', { name: 'Compatible only' });
    await compatible.click();
    await expect(compatible).toHaveAttribute('aria-pressed', 'true');
    await expect(rows).toHaveCount(17);
    await expect(model(page, largeModel)).toHaveCount(0);
    await expect(model(page, 'office-studio/devstral:24b')).toHaveCount(0);
    await expect(model(page, 'local-ollama/llama3.3:70b')).toBeVisible();
    await panel.getByRole('button', { name: 'Reasoning', exact: true }).click();
    await expect(rows).toHaveCount(2);
    await expect(model(page, 'local-ollama/deepseek-r1:32b')).toBeVisible();
    await expect(model(page, cloudModel)).toBeVisible();
    await panel.getByRole('button', { name: 'Reasoning', exact: true }).click();

    const search = panel.getByRole('textbox', { name: 'Search models' });
    await search.fill('DEVSTRAL repository');
    await expect(rows).toHaveCount(1);
    await expect(model(page, 'local-ollama/devstral:24b')).toBeVisible();
    await search.fill('no matching model');
    await expect(models(page)).toHaveText('No models match these filters.');
    await panel.getByRole('button', { name: 'Clear search' }).click();
    await expect(rows).toHaveCount(17);
  });

  test('shows runtime readiness, gates installs, and marks chat-only and cloud models', async ({ page }) => {
    await page.goto('/?localModels=local-only');
    const panel = await openLocalModels(page);
    const system = panel.getByRole('region', { name: 'System and telemetry' });
    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const cloud = model(page, cloudModel);
    await expect(cloud.getByText('Ollama Cloud', { exact: true })).toHaveAttribute('title', 'External inference through Ollama Cloud');
    await expect(cloud.getByText('Runs on remote host', { exact: true })).toBeVisible();
    await expect(cloud.getByText('Chat only', { exact: true })).toHaveCount(0);
    await expect(model(page, 'local-ollama/codestral:22b').getByText('Chat only', { exact: true }))
      .toHaveAttribute('title', 'Tool calling is unavailable');
    await expect(model(page, ollamaCoder).getByText('Ollama Cloud', { exact: true })).toHaveCount(0);

    const enableOllama = endpoints.getByRole('switch', { name: 'Enable Local Ollama', exact: true });
    const install = model(page, ollamaCoder).getByRole('button', { name: 'Install', exact: true });
    const prerequisite = 'Enable Local Ollama host to install';
    await expect(install).toBeEnabled();
    await enableOllama.click();
    const ollamaRuntime = system.locator('.lm-runtime-row .lm-inline').filter({ hasText: 'Ollama · Stopped · 0.12.3' });
    await expect(ollamaRuntime.getByText(prerequisite, { exact: true })).toBeVisible();
    await expect(model(page, ollamaCoder).getByText(prerequisite, { exact: true })).toBeVisible();
    await expect(install).toBeDisabled();
    await expect(install).toHaveAccessibleDescription(prerequisite);
    await expect(model(page, mlxDevstral).getByRole('button', { name: 'Install', exact: true })).toBeEnabled();
    await enableOllama.click();
    await expect(system.getByText('Ollama · Running · 0.12.3', { exact: true })).toBeVisible();
    await expect(install).toBeEnabled();
  });

  test('installs directly on the office host when Local Ollama is stopped', async ({ page }) => {
    await page.goto('/?localModels=lan-install');
    const panel = await openLocalModels(page);
    const target = panel.getByRole('combobox', { name: 'Install Ollama models on' });
    await expect(panel.getByText('Ollama · Stopped · 0.12.3', { exact: true })).toBeVisible();
    await expect(target).toHaveValue('office-studio');
    await expect(target.locator('option[value="local-ollama"]')).toHaveJSProperty('disabled', true);

    const offer = model(page, ollamaCoder);
    await offer.getByRole('button', { name: 'Install on Mac Studio · Office', exact: true }).click();
    const installed = model(page, 'office-studio/qwen3-coder:30b');
    await expect(installed.getByText('Mac Studio · Office', { exact: true })).toBeVisible();
    await expect(installed.getByRole('button', { name: 'Use', exact: true })).toBeEnabled();
    await expect(offer.getByRole('button', { name: 'Use', exact: true })).toHaveCount(0);
  });

  test('switches the Ollama install destination between local and LAN hosts', async ({ page }) => {
    await page.goto('/');
    const panel = await openLocalModels(page);
    const target = panel.getByRole('combobox', { name: 'Install Ollama models on' });
    const offer = model(page, ollamaCoder);
    const local = offer.getByRole('button', { name: 'Install', exact: true });
    const lan = offer.getByRole('button', { name: 'Install on Mac Studio · Office', exact: true });
    await expect(target).toHaveValue('local-ollama');
    await expect(local).toBeEnabled();
    await target.selectOption({ label: 'Mac Studio · Office' });
    await expect(target).toHaveValue('office-studio');
    await expect(lan).toBeEnabled();
    await expect(offer.getByText('Unknown fit', { exact: true })).toHaveAttribute('title', /^The remote host has not reported its hardware capacity\./);
    await target.selectOption({ label: 'Local Ollama' });
    await expect(target).toHaveValue('local-ollama');
    await expect(local).toBeEnabled();
    await expect(lan).toHaveCount(0);
  });

  test('preserves an explicit offline destination and discards a click pressed for a different host', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/');
    const panel = await openLocalModels(page);
    const target = panel.getByRole('combobox', { name: 'Install Ollama models on' });
    const offer = model(page, ollamaCoder);
    const local = offer.getByRole('button', { name: 'Install', exact: true });
    const office = offer.getByRole('button', { name: 'Install on Mac Studio · Office', exact: true });
    await expect(local).toBeEnabled();
    await local.dispatchEvent('pointerdown', { button: 0, pointerId: 1 });
    await target.selectOption('office-studio');
    await expect(office).toBeEnabled();
    await office.dispatchEvent('pointerup', { button: 0, pointerId: 1 });
    await office.dispatchEvent('click');
    expect(await localCalls(page, 'local_models_install')).toEqual([]);

    await page.evaluate(() => {
      const browser = window as unknown as LocalPreview;
      browser.__localTest.officeOffline = true;
      browser.__previewEmit('local-models-changed', { reason: 'discovery' });
    });
    await expect(target.locator('option:checked')).toHaveText('Mac Studio · Office · Offline');
    await expect(target).toHaveValue('office-studio');
    await expect(office).toBeDisabled();
    await expect(local).toHaveCount(0);
    expect(await localCalls(page, 'local_models_install')).toEqual([]);
  });

  test('uses local RAM compatibility for loopback and remote compatibility for LAN installs', async ({ page }) => {
    await page.route('**/src/preview-local-models.ts*', async route => {
      const response = await route.fetch();
      // Seed an offer carrying LAN fit data and the separate, incompatible local fit.
      const body = `${await response.text()}\nconst testOffer = ollamaOffers.get('gpt-oss:120b');\n`
        + 'testOffer.compatibility = remoteOllamaCompatibility(testOffer);\n';
      await route.fulfill({ response, body });
    });
    await page.goto('/');
    const panel = await openLocalModels(page);
    const target = panel.getByRole('combobox', { name: 'Install Ollama models on' });
    const row = model(page, largeModel);
    const compatible = panel.getByRole('button', { name: 'Compatible only' });
    await expect(target).toHaveValue('local-ollama');
    await expect(row.getByText('Incompatible', { exact: true })).toBeVisible();
    await expect(row.getByText('74 GB estimated memory', { exact: true })).toBeVisible();
    await expect(row.getByText('Runs on remote host', { exact: true })).toHaveCount(0);
    await expect(row.getByRole('button', { name: 'Install', exact: true })).toBeDisabled();
    await compatible.click();
    await expect(row).toHaveCount(0);

    await target.selectOption({ label: 'Mac Studio · Office' });
    await expect(compatible).toHaveAttribute('aria-pressed', 'true');
    await expect(row).toHaveCount(0);
    await compatible.click();
    await expect(row.getByText('Unknown fit', { exact: true })).toHaveAttribute('title', /^The remote host has not reported its hardware capacity\./);
    await expect(row.getByRole('button', { name: 'Install on Mac Studio · Office', exact: true })).toBeEnabled();
    await target.selectOption({ label: 'Local Ollama' });
    await expect(row.getByText('Incompatible', { exact: true })).toBeVisible();
    await compatible.click();
    await expect(row).toHaveCount(0);
  });

  test('omits local load and unload controls for an installed Ollama Cloud model', async ({ page }) => {
    await page.goto('/?localModels=ollama-cloud');
    const panel = await openLocalModels(page);
    await panel.getByRole('button', { name: /^Installed / }).click();
    const cloud = model(page, cloudModel);
    await expect(cloud.getByText('Ollama Cloud', { exact: true })).toBeVisible();
    await expect(cloud.getByRole('button', { name: 'Use', exact: true })).toBeEnabled();
    await expect(cloud.getByRole('button', { name: /^(Load|Unload)$/ })).toHaveCount(0);
  });

  test('omits Unload for a loaded Ollama Cloud model in the header and detached monitor', async ({ page }) => {
    const assertCloudResidency = async (monitor: Locator) => {
      const loaded = monitor.getByRole('region', { name: 'Loaded models' });
      const cloud = loaded.getByRole('listitem').filter({ hasText: 'GPT-OSS 120B Cloud' });
      await expect(cloud).toBeVisible();
      await expect(cloud.getByRole('button', { name: /^Unload/ })).toHaveCount(0);
      await expect(loaded.getByRole('button', { name: 'Unload Qwen2.5-Coder 7B from Local Ollama' })).toBeEnabled();
    };
    await page.goto('/?localModels=ollama-cloud');
    await (await enableHeaderMonitor(page)).press('Enter');
    await assertCloudResidency(monitorPopover(page));
    await page.goto('/local-monitor.html?localModels=ollama-cloud');
    await page.getByRole('button', { name: 'Expand monitor' }).click();
    await assertCloudResidency(page.getByRole('dialog', { name: 'Pinned Local Models monitor' }));
  });

  test('requires verification before loading an installed MLX cache import', async ({ page }) => {
    await page.goto('/?localModels=imported-cache');
    const panel = await openLocalModels(page);
    await panel.getByRole('button', { name: /^Installed / }).click();
    const row = model(page, mlxCoder);
    await expect(row.getByText('Active', { exact: true })).toBeVisible();
    await expect(row.getByRole('button', { name: /^(In use|Use)$/ })).toHaveCount(0);
    const badge = row.getByText('Imported cache · consent on run', { exact: true });
    await expect(badge).toBeVisible();
    await expect(badge).toHaveAttribute('title', /Verify and install before loading/);
    await expect(model(page, ollamaSmall).getByText(/Imported cache/)).toHaveCount(0);
    const load = row.getByRole('button', { name: 'Load', exact: true });
    await expect(load).toHaveCount(0);
    const remove = row.getByRole('button', { name: 'Remove', exact: true });
    await expect(remove).toHaveCount(0);
    await expect(row.getByText('Managed in Hugging Face cache', { exact: true })).toBeVisible();
    const revision = (await previewSnapshot(page)).hosts.find(host => host.id === 'local-mlx')!.hostRevision;
    await expect(page.evaluate(async ({ modelId, confirmedHostRevision }) => {
      const bridgePath = '/src/bridge.ts';
      const { call } = await import(bridgePath);
      await call('local_models_remove', { hostId: 'local-mlx', modelId, runtime: 'mlx', confirmedHostRevision });
    }, { modelId: mlxCoder, confirmedHostRevision: revision })).rejects.toThrow(/Remove it through your Hugging Face cache manager/);
    await expect(page.evaluate(async modelId => {
      const bridgePath = '/src/bridge.ts';
      const { call } = await import(bridgePath);
      await call('local_models_load', { hostId: 'local-mlx', modelId, runtime: 'mlx' });
    }, mlxCoder)).rejects.toThrow(/Verify and install this imported cache model before loading/);
    const verify = row.getByRole('button', { name: 'Verify & Install', exact: true });
    await verify.click();
    await expect(load).toBeEnabled();
    await expect(verify).toHaveCount(0);
    await expect(badge).toHaveCount(0);
    await expect(remove).toBeEnabled();
    await expect(row).toHaveCount(1);
    await load.click();
    await expect(row.getByRole('button', { name: 'Unload', exact: true })).toBeEnabled();
  });

  test('ignores older monitor preferences for Settings controls from events and refreshed overviews', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/');
    const panel = await openLocalModels(page);
    const hud = panel.getByRole('switch', { name: 'Show HUD in header' });
    const pin = panel.getByRole('button', { name: 'Pin Monitor', exact: true });
    const unpin = panel.getByRole('button', { name: 'Unpin Monitor', exact: true });
    const enabled = { enabled: true, pinned: true, expanded: false, keepOnScreen: true };
    const deliver = (preferences: LocalMonitorSnapshot['preferences']) => page.evaluate(preferences => {
      (window as unknown as LocalPreview).__previewEmit('local-monitor-preferences-changed', preferences);
    }, preferences);
    await deliver({ ...enabled, revision: 40 });
    await expect(hud).toBeChecked();
    await expect(unpin).toBeEnabled();
    await deliver({ ...enabled, revision: 42, enabled: false, pinned: false });
    await expect(hud).not.toBeChecked();
    await expect(pin).toBeEnabled();
    const stale = { ...enabled, revision: 41 };
    await deliver(stale);
    await expect(hud).not.toBeChecked();
    await expect(pin).toBeEnabled();

    const completed = await page.evaluate(preferences => {
      const browser = window as unknown as LocalPreview;
      const before = browser.__localTest.overviews;
      browser.__localTest.overviewPreferences = preferences;
      browser.__previewEmit('local-models-changed', { reason: 'unchanged' });
      return before;
    }, stale);
    await expect.poll(() => page.evaluate(() => (window as unknown as LocalPreview).__localTest.overviews)).toBeGreaterThan(completed);
    await expect(hud).not.toBeChecked();
    await expect(pin).toBeEnabled();
    await deliver({ ...enabled, revision: 43 });
    await expect(hud).toBeChecked();
    await expect(unpin).toBeEnabled();
  });

  for (const reason of ['inventory', 'catalog']) {
    test(`reloads an empty cached Local Models picker when ${reason} changes`, async ({ page }) => {
      await observeLocalCommands(page, 'window.__localTest = { overviews: 0, calls: [], localCatalog: [] };');
      await page.goto('/');
      const trigger = page.locator('#model-picker-trigger');
      const picker = composerPicker(page);
      const empty = picker.getByText('Install a model in Settings → Local Models to get started.', { exact: true });
      const loads = async () => (await localCalls(page, 'list_provider_models')).filter(call => call.args?.provider === 'local').length;
      const openLocalPicker = async () => {
        await trigger.click();
        await picker.getByRole('tab', { name: /^Local Models/ }).click();
      };
      await openLocalPicker();
      await expect(empty).toBeVisible();
      const before = await loads();
      expect(before).toBeGreaterThan(0);
      await page.keyboard.press('Escape');
      await expect(picker).toBeHidden();
      await openLocalPicker();
      await expect(empty).toBeVisible();
      expect(await loads()).toBe(before);
      await page.keyboard.press('Escape');
      await expect(picker).toBeHidden();

      await page.evaluate(reason => {
        const browser = window as unknown as LocalPreview;
        browser.__localTest.localCatalog = [{ id: 'local-ollama/new-model:7b', name: 'New local model', description: 'Ollama · Local' }];
        browser.__previewEmit('local-models-changed', { reason });
      }, reason);
      await openLocalPicker();
      await expect(picker.getByRole('option', { name: 'Local Models · New local model · Ollama', exact: true })).toBeVisible();
      await expect(empty).toBeHidden();
      expect(await loads()).toBe(before + 1);
    });
  }

  test('refreshes the open Local Models picker while preserving scroll, search, focus, and structured LAN labels', async ({ page }) => {
    const entries = Array.from({ length: 36 }, (_, index) => ({
      id: `local-ollama/needle-${index}`, name: `Needle model ${String(index).padStart(2, '0')}`, description: 'Ollama · Local',
    }));
    await observeLocalCommands(page, `window.__localTest = { overviews: 0, calls: [], localCatalog: ${JSON.stringify(entries)} };`);
    await page.goto('/');
    await page.locator('#model-picker-trigger').click();
    const picker = composerPicker(page);
    await picker.getByRole('tab', { name: /^Local Models/ }).click();
    const search = picker.getByRole('combobox', { name: 'Search harnesses and models' });
    await search.fill('needle');
    const input = (await search.elementHandle())!;
    const list = picker.getByRole('listbox', { name: 'Models' });
    await expect(list.getByRole('option', { name: /^Local Models · Needle model / })).toHaveCount(entries.length);
    const initialTop = await list.evaluate(element => {
      element.scrollTop = 350;
      return element.scrollTop;
    });
    expect(initialTop).toBeCloseTo(350, 0);
    await page.evaluate(entries => {
      const browser = window as unknown as LocalPreview;
      browser.__localTest.localCatalog = [
        ...entries,
        ...(['ollama', 'mlx', 'openai'] as const).map((runtime, index) => ({
          id: `lan-${index}/needle:7b`, name: 'Needle coder',
          description: 'Notes · Quick edits · Endpoint health', localRuntime: runtime,
          localHostScope: 'lan' as const, localHostName: 'GPU Office', localHostBuiltin: false,
        })),
        { id: 'local-ollama/other:7b', name: 'Other model', description: 'Ollama · Local' },
      ];
      browser.__previewEmit('local-models-changed', { reason: 'inventory' });
    }, entries);
    for (const runtime of ['Ollama', 'MLX', 'OpenAI-compatible']) {
      const option = list.getByRole('option', { name: `Local Models · Needle coder · ${runtime} · LAN · GPU Office`, exact: true });
      await expect(option.locator('.model-menu-endpoint')).toHaveText('GPU Office');
      await expect(option.locator('.model-menu-runtime')).toHaveText(runtime === 'OpenAI-compatible' ? 'OpenAI' : runtime);
      await expect(option).toHaveAttribute('title', 'Notes · Quick edits · Endpoint health');
    }
    await expect(picker.getByRole('option', { name: /Other model/ })).toHaveCount(0);
    expect(await list.evaluate(element => element.scrollTop)).toBe(initialTop);
    await expect(search).toHaveValue('needle');
    await expect(search).toBeFocused();
    expect(await input.evaluate(element => element === document.activeElement)).toBe(true);
  });

  test('leaves the entire Local Models Settings DOM untouched on an unchanged refresh', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/');
    const panel = await openLocalModels(page);
    const list = models(page);
    await expect(model(page, mlxCoder)).toBeVisible();
    // Let the segmented control finish its initial placement before measuring refresh mutations.
    const afterPaint = () => page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    await expect(panel.locator('.lm-tabs')).toHaveAttribute('data-segment-ready', '');
    await afterPaint();
    for (const empty of [false, true]) {
      if (empty) {
        await panel.getByRole('textbox', { name: 'Search models' }).fill('no matching model');
        await expect(list).toHaveText('No models match these filters.');
      }
      const mutations = await panel.evaluateHandle(element => {
        const records: string[] = [];
        const record = (entries: MutationRecord[]) => records.push(...entries.map(entry => `${entry.type}:${entry.attributeName ?? ''}`));
        const observer = new MutationObserver(record);
        observer.observe(element, { childList: true, subtree: true, attributes: true, characterData: true });
        return () => {
          record(observer.takeRecords());
          observer.disconnect();
          return records;
        };
      });
      const completed = await page.evaluate(() => {
        const browser = window as unknown as LocalPreview;
        const before = browser.__localTest.overviews;
        browser.__previewEmit('local-models-changed', { reason: 'unchanged' });
        return before;
      });
      await expect.poll(() => page.evaluate(() => (window as unknown as LocalPreview).__localTest.overviews)).toBeGreaterThan(completed);
      await afterPaint();
      expect(await mutations.evaluate(stop => stop())).toEqual([]);
      await mutations.dispose();
    }
  });

  test('offers an Ollama package on the selected destination even when it is installed locally', async ({ page }) => {
    await page.goto('/');
    const panel = await openLocalModels(page);
    const target = panel.getByRole('combobox', { name: 'Install Ollama models on' });
    const hostFilter = panel.getByRole('combobox', { name: 'Filter by host' });
    await panel.getByRole('textbox', { name: 'Search models' }).fill('qwen2.5-coder:7b');
    const rows = models(page).getByRole('listitem');
    const localUse = model(page, ollamaSmall).getByRole('button', { name: 'Use', exact: true });
    await expect(rows).toHaveCount(1);
    await expect(localUse).toBeEnabled();

    await target.selectOption({ label: 'Mac Studio · Office' });
    const officeInstall = models(page).getByRole('button', { name: 'Install on Mac Studio · Office', exact: true });
    await expect(rows).toHaveCount(2);
    await expect(localUse).toBeEnabled();
    await expect(officeInstall).toBeEnabled();

    await hostFilter.selectOption({ label: 'Mac Studio · Office' });
    await expect(rows).toHaveCount(1);
    await expect(localUse).toHaveCount(0);
    await expect(officeInstall).toBeEnabled();
    await officeInstall.click();

    const office = model(page, 'office-studio/qwen2.5-coder:7b');
    const officeUse = office.getByRole('button', { name: 'Use', exact: true });
    await expect(officeUse).toBeEnabled();
    await expect(office.getByRole('button', { name: 'Remove', exact: true })).toBeEnabled();
    await expect(rows).toHaveCount(1);
    await expect(officeInstall).toHaveCount(0);
    await hostFilter.selectOption({ label: 'All hosts' });
    await expect(rows).toHaveCount(2);
    await expect(localUse).toBeEnabled();
    await expect(officeUse).toBeEnabled();
  });

  test('limits installed models and Ollama offers to the filtered host', async ({ page }) => {
    await page.goto('/?localModels=multi-lan');
    const panel = await openLocalModels(page);
    const target = panel.getByRole('combobox', { name: 'Install Ollama models on' });
    const hostFilter = panel.getByRole('combobox', { name: 'Filter by host' });
    const list = models(page);
    await target.selectOption({ label: 'Linux 4090 Box' });
    const linuxInstall = list.getByRole('button', { name: 'Install on Linux 4090 Box', exact: true });
    await expect(linuxInstall.first()).toBeEnabled();
    await expect(model(page, 'linux-4090/qwen3-coder:30b')).toBeVisible();

    await hostFilter.selectOption({ label: 'Mac Studio · Office' });
    await expect(target).toHaveValue('office-studio');
    await expect(target).toBeDisabled();
    await expect(linuxInstall).toHaveCount(0);
    await expect(model(page, 'linux-4090/qwen3-coder:30b')).toHaveCount(0);
    await expect(model(page, 'office-studio/qwen3-coder:30b')).toBeVisible();
    await expect(list.getByRole('button', { name: 'Install on Mac Studio · Office', exact: true }).first()).toBeEnabled();

    await hostFilter.selectOption({ label: 'Local MLX' });
    await expect(target).toBeHidden();
    const rows = list.getByRole('listitem');
    await expect(rows).toHaveCount(7);
    expect(await rows.evaluateAll(items => items.every(row => row.getAttribute('data-model-id')?.startsWith('local-mlx/')))).toBe(true);
    await expect(list.getByRole('button', { name: /^Install on / })).toHaveCount(0);
  });

  test('distinguishes confirmed and unknown tool support in the catalog', async ({ page }) => {
    await page.goto('/?localModels=tool-support');
    const panel = await openLocalModels(page);
    const search = panel.getByRole('textbox', { name: 'Search models' });
    for (const [name, id, badge] of [
      ['Qwen3-Coder', mlxCoder, 'Agentic'],
      ['Phi-4', 'local-ollama/phi4:14b', 'Chat only'],
      ['Gemma 3', 'local-mlx/mlx-community/gemma-3-27b-it-4bit', 'Chat only'],
      ['Custom Assistant', 'office-studio/custom-assistant:latest', 'Tool support unknown'],
    ] as const) {
      await search.fill(name);
      const row = model(page, id);
      await expect(row).toBeVisible();
      const badges = row.getByText(/^(Agentic|Chat only|Tool support unknown)$/);
      await expect(badges).toHaveText(badge);
      await expect(badges).toBeVisible();
    }
  });

  test('installs with live progress, then loads, unloads, uses, and removes the installed model', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/');
    const panel = await openLocalModels(page);
    const row = model(page, mlxDevstral);
    const install = row.getByRole('button', { name: 'Install', exact: true });
    const use = row.getByRole('button', { name: 'Use', exact: true });
    const load = row.getByRole('button', { name: 'Load', exact: true });
    const unload = row.getByRole('button', { name: 'Unload', exact: true });
    await install.click();
    const progress = row.getByRole('progressbar', { name: 'Installing Devstral Small 24B' });
    await expect(progress).toHaveAttribute('aria-valuenow', /^[1-9]0$/);
    await expect(use).toBeEnabled();
    await expect(progress).toBeHidden();
    await expect(panel.locator('[data-lm-download-status]')).toHaveText('Devstral Small 24B: Download complete');

    await load.click();
    await expect(unload).toBeEnabled();
    await expect(row.getByText(/^Loaded · /)).toBeVisible();
    await unload.click();
    await expect(load).toBeEnabled();
    await expect(row.getByText(/^Loaded · /)).toHaveCount(0);

    await use.click();
    await expect(settings(page)).toBeHidden();
    const composerModel = page.locator('#model-picker-trigger');
    await expect(composerModel).toHaveAccessibleName(/Model: .*Devstral Small 24B/);
    await expect(composerModel.locator('svg[data-provider="local"]')).toBeVisible();
    await expect.poll(() => localCalls(page, 'local_models_set_default')).toEqual([
      expect.objectContaining({ args: { modelKey: mlxDevstral } }),
    ]);

    await openLocalModels(page);
    const active = row.getByText('Active', { exact: true });
    await expect(active).toBeVisible();
    const useButton = row.getByRole('button', { name: /^(In use|Use)$/ });
    await expect(useButton).toHaveCount(0);
    const remove = row.getByRole('button', { name: 'Remove', exact: true });
    const confirm = row.getByRole('button', { name: 'Confirm remove' });
    await remove.click();
    await expect(confirm).toBeFocused();
    await row.getByRole('button', { name: 'Cancel', exact: true }).click();
    await expect(active).toBeVisible();
    await expect(useButton).toHaveCount(0);
    await remove.click();
    await confirm.click();
    await expect(install).toBeEnabled();
    await expect(use).toHaveCount(0);

    await settings(page).getByRole('button', { name: 'Back to the workspace' }).click();
    await expect(composerModel).toHaveAccessibleName(/Model: .*Local model unavailable/);
    await composerModel.click();
    const picker = composerPicker(page);
    await expect(picker.getByText('Local model unavailable. Choose an installed local model.', { exact: true })).toBeVisible();
    await expect(picker.getByRole('option', { name: /Devstral Small 24B.*MLX/ })).toHaveCount(0);
    await picker.getByRole('option', { name: 'Local Models · Qwen2.5-Coder 7B · Ollama', exact: true }).click();
    await expect(picker).toBeHidden();
    await expect(composerModel).toHaveAccessibleName(/Model: .*Qwen2\.5-Coder 7B/);
  });

  test('keeps installed LAN models distinct in the picker and deduplicates catalog offers before pagination', async ({ page }) => {
    await page.goto('/?localModels=multi-lan');
    const panel = await openLocalModels(page);
    const catalog = panel.getByRole('region', { name: 'Model catalog' });
    await expect(catalog.getByRole('combobox', { name: 'Sort models' })).toHaveValue('popular');
    const rows = models(page).getByRole('listitem');
    await expect(rows).toHaveCount(21);
    await expect(catalog.getByRole('button', { name: /^Show \d+ more/ })).toBeHidden();
    const ids = await rows.evaluateAll(items => items.map(row => row.getAttribute('data-model-id')));
    expect(ids.filter(id => id?.startsWith('local-mlx/'))).toHaveLength(7);
    expect(ids[0]).toBe(mlxCoder);
    expect(ids.indexOf(ollamaCoder)).toBeLessThan(ids.indexOf(mlx32B));
    expect(ids.indexOf(mlx32B)).toBeLessThan(ids.indexOf('local-ollama/llama3.3:70b'));
    await expect(model(page, 'local-ollama/qwen2.5-coder:32b')).toBeVisible();
    await expect(models(page).locator('[data-model-id^="lan-ollama-"][data-model-id$="/qwen2.5-coder:32b"]')).toHaveCount(0);

    await model(page, 'office-studio/qwen3-coder:30b').getByRole('button', { name: 'Use', exact: true }).click();
    await page.locator('#model-picker-trigger').click();
    const picker = composerPicker(page);
    for (const host of ['Mac Studio · Office', 'Linux 4090 Box']) {
      const option = picker.getByRole('option', { name: `Local Models · Qwen3-Coder 30B · Ollama · LAN · ${host}`, exact: true });
      await expect(option.getByText(host, { exact: true })).toBeVisible();
    }
  });

  test('wraps long same-prefix LAN host names without clipping their distinct rack labels', async ({ page }) => {
    await page.goto('/?localModels=long-lan-names');
    await openLocalModels(page);
    await model(page, 'office-studio/qwen3-coder:30b').getByRole('button', { name: 'Use', exact: true }).click();
    await expect(settings(page)).toBeHidden();
    await page.setViewportSize({ width: 360, height: 740 });
    await page.locator('#model-picker-trigger').press('Enter');
    const picker = composerPicker(page);
    for (const rack of ['East Rack', 'West Rack']) {
      const host = `Engineering GPU Cluster · ${rack}`;
      const option = picker.getByRole('option', { name: `Local Models · Qwen3-Coder 30B · Ollama · LAN · ${host}`, exact: true });
      const label = option.getByText(host, { exact: true });
      await label.scrollIntoViewIfNeeded();
      await expect(label).toBeInViewport({ ratio: 1 });
      const layout = await label.evaluate(element => {
        const bounds = element.getBoundingClientRect();
        const row = element.closest('[role="option"]')!.getBoundingClientRect();
        const range = document.createRange();
        range.selectNodeContents(element);
        const lines = Array.from(range.getClientRects());
        return {
          lines: lines.length,
          fits: lines.every(line => line.left >= bounds.left - 0.5 && line.right <= bounds.right + 0.5
            && line.top >= row.top - 0.5 && line.bottom <= row.bottom + 0.5),
        };
      });
      expect(layout.lines).toBeGreaterThan(1);
      expect(layout.fits).toBe(true);
    }
  });

  test('can cancel a download after transfer begins', async ({ page }) => {
    await page.goto('/');
    const panel = await openLocalModels(page);
    const row = model(page, ollamaCoder);
    const install = row.getByRole('button', { name: 'Install', exact: true });
    await install.click();
    const progress = row.getByRole('progressbar', { name: 'Installing Qwen3-Coder 30B A3B' });
    await expect(progress).toHaveAttribute('aria-valuenow', /^[1-9]0$/);
    await row.getByRole('button', { name: 'Cancel', exact: true }).click();
    await expect(panel.locator('[data-lm-download-status]')).toHaveText('Qwen3-Coder 30B A3B: Download cancelled');
    await expect(progress).toBeHidden();
    await expect(install).toBeEnabled();
    await expect(row.getByRole('button', { name: 'Use', exact: true })).toHaveCount(0);
  });

  test('retains an Office cancellation across Settings reopen until dismissed, then shows a new cancellation', async ({ page }) => {
    const error = 'Cancellation could not reconcile inventory on this host.';
    await page.clock.install();
    await page.goto('/?localModels=cancel-reconciliation');
    const panel = await openLocalModels(page);
    const target = panel.getByRole('combobox', { name: 'Install Ollama models on' });
    await page.clock.pauseAt(await page.evaluate(() => Date.now() + 5_000));
    const offer = model(page, ollamaCoder);
    const downloading = model(page, 'download/office-studio/qwen3-coder:30b');
    const result = downloading.getByText(`Mac Studio · Office · ${error}`, { exact: true });
    const cancelOfficeDownload = async () => {
      await target.selectOption('office-studio');
      await offer.getByRole('button', { name: 'Install on Mac Studio · Office', exact: true }).click();
      await expect(offer.getByRole('progressbar')).toBeVisible();
      await page.clock.runFor(300);
      await target.selectOption('local-ollama');
      await expect(offer.getByRole('button', { name: 'Install', exact: true })).toBeEnabled();
      await expect(downloading.getByRole('progressbar')).toBeVisible();
      await expect(downloading.locator('.lm-download-detail')).toContainText('Mac Studio · Office');
      await downloading.getByRole('button', { name: 'Cancel', exact: true }).click();
      await expect(panel.locator('[data-lm-download-status]')).toHaveText('Qwen3-Coder 30B A3B: Download cancelled');
      await expect(downloading.getByRole('progressbar')).toHaveCount(0);
      await expect(result).toBeVisible();
    };
    const reopen = async () => {
      await settings(page).getByRole('button', { name: 'Back to the workspace' }).click();
      await expect(settings(page)).toBeHidden();
      await openLocalModels(page);
    };
    await cancelOfficeDownload();
    await reopen();
    await expect(target).toHaveValue('local-ollama');
    await expect(result).toBeVisible();
    await downloading.getByRole('button', { name: 'Dismiss', exact: true }).click();
    await expect(downloading).toHaveCount(0);
    await panel.getByRole('button', { name: 'Refresh MLX trending', exact: true }).click();
    await expect(panel.locator('[data-lm-notice]')).toContainText('Updated 8 models.');
    await expect(downloading).toHaveCount(0);
    await reopen();
    await expect(downloading).toHaveCount(0);
    await cancelOfficeDownload();
  });

  test('confirms the first Ollama load and then unloads and reloads on the same host without prompting', async ({ page }) => {
    await observeLocalCommands(page);
    await page.route('**/src/preview-local-models.ts*', async route => {
      const response = await route.fetch();
      const body = `${await response.text()}\nmodels.get('local-ollama/qwen2.5-coder:7b').loaded = false;\n`;
      await route.fulfill({ response, body });
    });
    await page.goto('/');
    await openLocalModels(page);
    const revision = (await previewSnapshot(page)).hosts.find(host => host.id === 'local-ollama')!.hostRevision;
    expect(revision).toBeGreaterThan(0);
    const row = model(page, ollamaSmall);
    const load = row.getByRole('button', { name: 'Load', exact: true });
    const unload = row.getByRole('button', { name: 'Unload', exact: true });
    await load.click();
    const confirm = row.getByRole('button', { name: 'Confirm & Load', exact: true });
    await expect(confirm).toBeVisible();
    await expect(row.getByText(/Continue only if you trust this host/)).toBeVisible();
    await expect(row.getByText(/authorizes Load and Unload for this Ollama host revision only\. Conversation prompts require separate confirmation/)).toBeVisible();
    expect(await localCalls(page, 'local_models_load')).toEqual([]);
    await confirm.click();
    await expect(unload).toBeEnabled();
    expect((await localCalls(page, 'local_models_load'))[0].args).toMatchObject({
      hostId: 'local-ollama', confirmed: true, confirmedHostRevision: revision,
    });
    await unload.click();
    await expect(load).toBeEnabled();
    await expect(row.getByRole('button', { name: 'Confirm & Unload' })).toHaveCount(0);
    expect((await localCalls(page, 'local_models_unload'))[0].args).not.toHaveProperty('confirmed');
    await load.click();
    await expect(unload).toBeEnabled();
    expect((await localCalls(page, 'local_models_load'))[1].args).not.toHaveProperty('confirmed');
  });

  test('confirms the first Ollama unload from the monitor while MLX unload stays one-click', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/');
    const trigger = await enableHeaderMonitor(page);
    const revision = (await previewSnapshot(page)).hosts.find(host => host.id === 'local-ollama')!.hostRevision;
    expect(revision).toBeGreaterThan(0);
    await trigger.press('Enter');
    const loaded = monitorPopover(page).getByRole('region', { name: 'Loaded models' });
    const small = loaded.getByRole('listitem').filter({ hasText: 'Qwen2.5-Coder 7B' });
    await small.getByRole('button', { name: 'Unload Qwen2.5-Coder 7B from Local Ollama' }).click();
    const confirm = small.getByRole('button', { name: 'Confirm & Unload', exact: true });
    await expect(confirm).toBeVisible();
    await expect(small.getByText(/authorizes Load and Unload for this Ollama host revision only\. Conversation prompts require separate confirmation/)).toBeVisible();
    expect(await localCalls(page, 'local_models_unload')).toEqual([]);
    await confirm.click();
    await expect(small).toHaveCount(0);
    expect((await localCalls(page, 'local_models_unload'))[0].args).toMatchObject({
      hostId: 'local-ollama', confirmed: true, confirmedHostRevision: revision,
    });
    await loaded.getByRole('button', { name: 'Unload Qwen3-Coder 30B A3B from Local MLX' }).click();
    await expect(loaded.getByRole('listitem')).toHaveCount(0);
    expect((await localCalls(page, 'local_models_unload'))[1].args).not.toHaveProperty('confirmed');
  });

  test('invalidates Ollama confirmation when the same host API key is rotated', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/');
    const panel = await openLocalModels(page);
    const hostId = 'office-studio';
    const modelId = `${hostId}/devstral:24b`;
    const currentHost = async () => (await previewSnapshot(page)).hosts.find(host => host.id === hostId)!;
    const before = await currentHost();
    expect(before.hostRevision).toBeGreaterThan(0);
    const row = model(page, modelId);
    const load = row.getByRole('button', { name: 'Load', exact: true });
    const confirm = row.getByRole('button', { name: 'Confirm & Load', exact: true });
    await load.click();
    await expect(confirm).toBeFocused();

    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const host = endpoints.getByRole('listitem').filter({ hasText: before.name });
    await host.getByRole('button', { name: 'Edit', exact: true }).click();
    await endpoints.getByLabel(/^API key/).fill('preview-rotated-key');
    await endpoints.getByRole('button', { name: 'Save host', exact: true }).click();
    await expect.poll(async () => (await currentHost()).hostRevision).toBeGreaterThan(before.hostRevision!);
    const after = await currentHost();
    expect(after.url).toBe(before.url);
    expect(after.hasApiKey).toBe(true);
    await expect(confirm).toBeHidden();
    await expect(load).toBeEnabled();
    expect(await localCalls(page, 'local_models_load')).toEqual([]);

    await expect(page.evaluate(async args => {
      const bridgePath = '/src/bridge.ts';
      const { call } = await import(bridgePath);
      await call('local_models_load', args);
    }, { hostId, modelId, runtime: 'ollama', confirmed: true, confirmedHostRevision: before.hostRevision })).rejects.toThrow(/Ollama host settings changed/);
    expect((await previewSnapshot(page)).loadedModels.some(model => model.modelId === modelId)).toBe(false);
    await load.click();
    await expect(confirm).toBeVisible();
    await confirm.click();
    await expect(row.getByRole('button', { name: 'Unload', exact: true })).toBeEnabled();
    expect((await localCalls(page, 'local_models_load')).at(-1)?.args).toMatchObject({
      hostId, modelId, confirmed: true, confirmedHostRevision: after.hostRevision,
    });
  });

  test('binds model removal to the confirmed host revision and invalidates it on key rotation', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/');
    const panel = await openLocalModels(page);
    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const hostId = 'office-studio';
    const modelId = `${hostId}/devstral:24b`;
    const currentHost = async () => (await previewSnapshot(page)).hosts.find(host => host.id === hostId)!;
    const before = await currentHost();
    const row = model(page, modelId);
    const remove = row.getByRole('button', { name: 'Remove', exact: true });
    const confirm = row.getByRole('button', { name: 'Confirm remove', exact: true });
    await remove.click();
    await expect(confirm).toBeFocused();
    await endpoints.getByRole('listitem').filter({ hasText: before.name }).getByRole('button', { name: 'Edit', exact: true }).click();
    await endpoints.getByLabel(/^API key/).fill('replacement-preview-key');
    await endpoints.getByRole('button', { name: 'Save host' }).click();
    await expect.poll(async () => (await currentHost()).hostRevision).toBeGreaterThan(before.hostRevision!);
    const rotated = await currentHost();
    expect(rotated.url).toBe(before.url);
    await expect(confirm).toHaveCount(0);
    await expect(remove).toBeEnabled();
    expect(await localCalls(page, 'local_models_remove')).toEqual([]);

    for (const revision of [undefined, before.hostRevision]) {
      await expect(page.evaluate(async args => {
        const bridgePath = '/src/bridge.ts';
        const { call } = await import(bridgePath);
        await call('local_models_remove', args);
      }, { hostId, modelId, runtime: 'ollama', ...(revision === undefined ? {} : { confirmedHostRevision: revision }) }))
        .rejects.toThrow(/Review and confirm removal again/);
      await expect(remove).toBeEnabled();
    }
    await remove.click();
    await confirm.click();
    await expect(row).toHaveCount(0);
    expect((await localCalls(page, 'local_models_remove')).at(-1)?.args).toMatchObject({
      hostId, modelId, confirmedHostRevision: rotated.hostRevision,
    });
  });

  test('clears the old installed inventory and its removal confirmation when a LAN endpoint changes', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/');
    const panel = await openLocalModels(page);
    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const host = endpoints.getByRole('listitem').filter({ hasText: 'Mac Studio · Office' });
    const installed = model(page, 'office-studio/devstral:24b');
    await installed.getByRole('button', { name: 'Remove', exact: true }).click();
    await expect(installed.getByRole('button', { name: 'Confirm remove' })).toBeFocused();
    await host.getByRole('button', { name: 'Edit', exact: true }).click();
    await endpoints.getByRole('textbox', { name: 'Host IP / URL' }).fill('192.168.1.50');
    await endpoints.getByRole('button', { name: 'Save host' }).click();
    await expect(host.getByText('http://192.168.1.50:11434', { exact: true })).toBeVisible();
    await expect(installed).toHaveCount(0);
    const office = (await previewSnapshot(page)).hosts.find(host => host.id === 'office-studio')!;
    expect(office.installedModelCount).toBe(0);
    expect(await localCalls(page, 'local_models_remove')).toEqual([]);
  });

  test('clears built-in Ollama installed inventory and the default model when its port changes', async ({ page }) => {
    const discovered = 'local-ollama/preview-discovered:latest';
    await page.route('**/src/preview-local-models.ts*', async route => {
      const response = await route.fetch();
      const id = JSON.stringify(discovered);
      await route.fulfill({ response, body: `${await response.text()}
        models.set(${id}, {
          ...models.get('local-ollama/qwen2.5-coder:7b'), id: ${id}, modelKey: ${id},
          name: 'Discovered Ollama model', runtimeModelId: 'preview-discovered:latest', customInstalled: true,
        });
      ` });
    });
    await page.goto('/');
    const panel = await openLocalModels(page);
    const overview = () => page.evaluate(async (): Promise<LocalModelsOverview> => {
      const bridgePath = '/src/bridge.ts';
      const { call } = await import(bridgePath);
      return call('local_models_overview');
    });
    await page.evaluate(async modelKey => {
      const bridgePath = '/src/bridge.ts';
      const { call } = await import(bridgePath);
      await call('local_models_set_default', { modelKey });
    }, discovered);
    const before = await overview();
    expect(before.defaultModelKey).toBe(discovered);
    expect(before.models.find(model => model.id === discovered)?.installed).toBe(true);
    expect(before.models.find(model => model.id === ollamaSmall)).toMatchObject({ installed: true, loaded: true });
    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const ollama = endpoints.getByRole('listitem').filter({ hasText: 'Local Ollama' });
    await ollama.getByRole('button', { name: 'Edit', exact: true }).click();
    await endpoints.getByRole('textbox', { name: 'Host IP / URL' }).fill('127.0.0.1:11435');
    await endpoints.getByRole('button', { name: 'Save host' }).click();
    await expect(ollama.getByText('http://127.0.0.1:11435', { exact: true })).toBeVisible();
    const after = await overview();
    expect(after.defaultModelKey).toBeNull();
    expect(after.hosts.find(host => host.id === 'local-ollama')).toMatchObject({ installedModelCount: 0, loadedModelCount: 0 });
    expect(after.models.find(model => model.id === ollamaSmall)).toMatchObject({ installed: false, loaded: false });
    expect(after.models.some(model => model.id === discovered)).toBe(false);
    expect(after.models.find(model => model.id === mlxCoder)?.installed).toBe(true);
  });

  test('validates managed MLX endpoints and refuses to test disabled hosts in the preview', async ({ page }) => {
    await page.goto('/');
    const { valid, invalid, disabled } = await page.evaluate(async () => {
      const bridgePath = '/src/bridge.ts';
      const { call } = await import(bridgePath);
      const input = { id: 'local-mlx', name: 'Local MLX', runtime: 'mlx', enabled: true };
      const errorFrom = async (operation: Promise<unknown>) => {
        try { await operation; return null; } catch (error) { return String(error); }
      };
      const valid = await call('local_models_save_host', { input: { ...input, url: '127.0.0.1:8091' } });
      const invalid = [];
      for (const url of ['https://127.0.0.1:8091', 'http://127.0.0.1:8091/invalid', 'http://192.168.1.50:8091']) {
        invalid.push(await errorFrom(call('local_models_save_host', { input: { ...input, url } })));
      }
      await call('local_models_save_host', { input: { ...input, url: '127.0.0.1:8091', enabled: false } });
      const disabled = await errorFrom(call('local_models_test_host', { hostId: input.id }));
      return { valid, invalid, disabled };
    });
    expect(valid).toMatchObject({ id: 'local-mlx', runtime: 'mlx', url: 'http://127.0.0.1:8091' });
    for (const error of invalid) expect(error).toMatch(/Managed MLX needs a built-in HTTP endpoint/);
    expect(disabled).toMatch(/saved host changed or was disabled/);
  });

  test('sets the default local model from Settings with no open task', async ({ page }) => {
    const errors: string[] = [];
    page.on('pageerror', error => errors.push(error.message));
    await observeLocalCommands(page, 'sessions = [];');
    await page.goto('/');
    await openLocalModels(page);
    await expect(page.locator('.task-item[aria-current="page"]')).toHaveCount(0);
    const row = model(page, ollamaSmall);
    await row.getByRole('button', { name: 'Use', exact: true }).click();
    await expect(page.locator('#toast')).toContainText('Default local model set to Qwen2.5-Coder 7B');
    await expect(settings(page)).toBeHidden();
    await openLocalModels(page);
    await expect(row.getByText('Active', { exact: true })).toBeVisible();
    await expect(row.getByRole('button', { name: /^(In use|Use)$/ })).toHaveCount(0);
    expect(await localCalls(page, 'local_models_set_default')).toEqual([
      expect.objectContaining({ args: { modelKey: ollamaSmall } }),
    ]);
    expect(errors).toEqual([]);
  });

  test('keeps an E2B task on its cloud harness when Settings Use is attempted', async ({ page }) => {
    await observeLocalCommands(page, `sessions = sessions.map(task => task.id === 'session-1' ? {
      ...task, cloud: { provider: 'e2b', label: 'E2B', machine: 'test-e2b', stage: 'ready', detail: null },
    } : task);`);
    await page.goto('/');
    const computer = page.locator('#composer-area .composer-computer-fixed');
    await expect(computer).toHaveText('on E2B');
    const trigger = page.locator('#model-picker-trigger');
    await expect(trigger).toHaveAccessibleName('Model: Claude Sonnet 5');
    const original = await trigger.getAttribute('aria-label');
    await openLocalModels(page);
    const row = model(page, ollamaSmall);
    await row.getByRole('button', { name: 'Use', exact: true }).click();
    await expect(row.getByText(/Local models run on this computer and cannot be used on a cloud task/)).toBeVisible();
    expect(await localCalls(page, 'local_models_set_default')).toEqual([]);
    await expect(settings(page)).toBeVisible();
    await settings(page).getByRole('button', { name: 'Back to the workspace' }).click();
    await expect(computer).toHaveText('on E2B');
    await expect(trigger).toHaveAccessibleName(original!);
    await trigger.click();
    const picker = composerPicker(page);
    await expect(picker).toBeVisible();
    await expect(picker.getByRole('tab', { name: /^Local Models/ })).toHaveCount(0);
    await expect(picker.getByRole('option', { name: /^Local Models/ })).toHaveCount(0);
  });

  test('leaves the active task model unchanged when Settings Use cannot save the default', async ({ page }) => {
    await observeLocalCommands(page, 'window.__localTest = { overviews: 0, calls: [], rejectDefault: true };');
    await page.goto('/');
    const trigger = page.locator('#model-picker-trigger');
    await expect(trigger).toHaveAccessibleName('Model: Claude Sonnet 5');
    await openLocalModels(page);
    const row = model(page, ollamaSmall);
    await row.getByRole('button', { name: 'Use', exact: true }).click();
    await expect(row.getByText('Could not save the default local model.', { exact: true })).toBeVisible();
    expect(await localCalls(page, 'local_models_set_default')).toEqual([
      expect.objectContaining({ args: { modelKey: ollamaSmall } }),
    ]);
    expect(await localCalls(page, 'configure_session')).toEqual([]);
    await expect(settings(page)).toBeVisible();
    await settings(page).getByRole('button', { name: 'Back to the workspace' }).click();
    await expect(trigger).toHaveAccessibleName('Model: Claude Sonnet 5');
  });

  test('shows separated connection details and distinct stylesheet colors for offline and unchecked hosts', async ({ page }) => {
    await page.route('**/src/preview-local-models.ts*', async route => {
      const response = await route.fetch();
      await route.fulfill({ response, body: `${await response.text()}
        Object.assign(office, { reachable: false, lastError: 'Connection refused' });
        Object.assign(hosts.get('linux-4090'), { reachable: false, lastError: null, lastCheckedAtMs: null });
      ` });
    });
    await page.goto('/?localModels=multi-lan');
    const panel = await openLocalModels(page);
    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const status = (id: string) => endpoints.locator(`[data-id="${id}"] .lm-status`);
    await expect(status('local-ollama')).toHaveText('Connected · 1 ms · 1 model · 1 loaded');
    const offline = status('office-studio');
    const unchecked = status('linux-4090');
    await expect(offline).toContainText(/^Offline · /);
    await expect(unchecked).toContainText(/^Unchecked · /);
    const dotColors: string[] = [];
    for (const host of [offline, unchecked]) {
      const dot = host.locator('.ds-dot');
      await expect(dot).toBeVisible();
      expect(await dot.getAttribute('style')).toBeNull();
      dotColors.push(await dot.evaluate(element => getComputedStyle(element).backgroundColor));
    }
    expect(dotColors[0]).not.toEqual(dotColors[1]);
  });

  test('rates and sorts Ollama offers using saved LAN capacity and clears unattended opt-in on retarget', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/?localModels=multi-lan');
    const panel = await openLocalModels(page);
    const hostFilter = panel.getByRole('combobox', { name: 'Filter by host' });
    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const office = endpoints.getByRole('listitem').filter({ hasText: 'Mac Studio · Office' });
    const edit = office.getByRole('button', { name: 'Edit', exact: true });
    const unattended = endpoints.getByRole('checkbox', { name: /Allow unattended Ollama runs/ });
    const save = endpoints.getByRole('button', { name: 'Save host', exact: true });
    const currentOffice = async () => (await previewSnapshot(page)).hosts.find(host => host.id === 'office-studio');
    const offer = (name: string) => models(page).getByRole('listitem').filter({ has: page.getByText(name, { exact: true }) });
    const small = offer('Qwen2.5-Coder 7B');
    await hostFilter.selectOption('office-studio');
    await expect(small.getByRole('button', { name: 'Install on Mac Studio · Office', exact: true })).toBeEnabled();
    await expect(small.locator('.lm-compat')).toHaveText('Unknown fit');
    await edit.click();
    await endpoints.getByRole('spinbutton', { name: 'System RAM (GB, optional)', exact: true }).fill('48');
    await endpoints.getByRole('spinbutton', { name: 'Bandwidth (GB/s, optional)', exact: true }).fill('380');
    await expect(unattended).not.toBeChecked();
    await unattended.check();
    await save.click();
    await expect.poll(currentOffice).toMatchObject({ hardwareRamGb: 48, hardwareBandwidthGbs: 380, allowUnattendedOllama: true });
    expect((await localCalls(page, 'local_models_save_host')).at(-1)?.args).toMatchObject({
      input: { id: 'office-studio', hardwareRamGb: 48, hardwareBandwidthGbs: 380, allowUnattendedOllama: true },
    });
    await expect(small.locator('.lm-compat')).toHaveText(/^Fits comfortably · ~[\d.]+ tok\/s$/);
    await expect(offer('Qwen3-Coder-Next').locator('.lm-compat')).toHaveText('Insufficient memory');
    await panel.getByRole('combobox', { name: 'Sort models' }).selectOption('fastest');
    const speeds = await models(page).locator('.lm-compat').evaluateAll(badges => badges
      .flatMap(badge => {
        const match = badge.textContent?.match(/~([\d.]+) tok\/s/);
        return match ? [Number(match[1])] : [];
      }));
    expect(new Set(speeds).size).toBeGreaterThan(2);
    expect(speeds).toEqual([...speeds].sort((a, b) => b - a));
    await hostFilter.selectOption('linux-4090');
    await expect(small.getByRole('button', { name: 'Install on Linux 4090 Box', exact: true })).toBeEnabled();
    await expect(small.locator('.lm-compat')).toHaveText('Unknown fit');
    await expect(panel.locator('[data-lm-speed-notice]')).toBeVisible();

    await edit.click();
    await expect(unattended).toBeChecked();
    await endpoints.getByRole('textbox', { name: 'Host IP / URL' }).fill('192.168.1.50');
    await expect(unattended).toBeDisabled();
    await save.click();
    await expect.poll(currentOffice).toMatchObject({ url: 'http://192.168.1.50:11434', allowUnattendedOllama: false });
    await edit.click();
    await expect(unattended).not.toBeChecked();
  });

  test('saves discrete GPU VRAM on an Ollama LAN host and updates the model fit and speed', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/');
    const panel = await openLocalModels(page);
    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const office = endpoints.getByRole('listitem').filter({ hasText: 'Mac Studio · Office' });
    const edit = office.getByRole('button', { name: 'Edit', exact: true });
    const save = endpoints.getByRole('button', { name: 'Save host', exact: true });
    const vram = endpoints.getByRole('spinbutton', { name: 'GPU VRAM (GB)', exact: true });
    await panel.getByRole('combobox', { name: 'Filter by host' }).selectOption('office-studio');
    const badge = models(page).getByRole('listitem').filter({ has: page.getByText('Llama 3.3 70B', { exact: true }) }).locator('.lm-compat');
    await edit.click();
    await endpoints.getByRole('spinbutton', { name: 'System RAM (GB, optional)', exact: true }).fill('128');
    await endpoints.getByRole('spinbutton', { name: 'Bandwidth (GB/s, optional)', exact: true }).fill('1008');
    await expect(vram).toHaveValue('');
    await save.click();
    await expect(badge).toHaveText(/^Fits comfortably · ~[\d.]+ tok\/s$/);
    const speed = async () => Number((await badge.textContent())!.match(/~([\d.]+) tok\/s/)![1]);
    const unifiedSpeed = await speed();

    await edit.click();
    await vram.fill('24');
    await save.click();
    await expect(badge).toHaveText(/^Fits with limited headroom · ~[\d.]+ tok\/s$/);
    expect(await speed()).toBeLessThan(unifiedSpeed);
    expect((await localCalls(page, 'local_models_save_host')).at(-1)?.args).toMatchObject({
      input: { id: 'office-studio', hardwareRamGb: 128, hardwareVramGb: 24, hardwareBandwidthGbs: 1008 },
    });
    await edit.click();
    await expect(vram).toHaveValue('24');
  });

  test('rejects an API key for a plain HTTP external endpoint before testing or saving it', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/');
    const panel = await openLocalModels(page);
    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    await endpoints.getByRole('button', { name: 'Connect LAN computer', exact: true }).click();
    await endpoints.getByRole('textbox', { name: 'Name', exact: true }).fill('External test endpoint');
    const url = endpoints.getByRole('textbox', { name: 'Host IP / URL' });
    await url.fill('http://models.example.com:11434');
    await expect(url).toHaveAttribute('aria-invalid', 'false');
    await expect(url).toHaveAccessibleDescription(/External · http:\/\/models\.example\.com:11434/);
    await endpoints.getByLabel(/^API key/).fill('preview-only-key');
    await expect(url).toHaveAttribute('aria-invalid', 'true');
    await expect(url).toHaveAccessibleDescription('External hosts require https:// when using an API key.');
    await endpoints.getByRole('button', { name: 'Test connection', exact: true }).click();
    await expect(url).toBeFocused();
    await endpoints.getByRole('button', { name: 'Save host', exact: true }).click();
    await expect(url).toBeFocused();
    expect(await localCalls(page, 'local_models_test_host')).toEqual([]);
    expect(await localCalls(page, 'local_models_save_host')).toEqual([]);
  });

  test('probes only the saved or re-enabled LAN host until an explicit monitor refresh', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/?localModels=multi-lan');
    const panel = await openLocalModels(page);
    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const office = endpoints.getByRole('listitem').filter({ hasText: 'Mac Studio · Office' });
    let start = (await localCalls(page, 'local_models_overview')).length;
    const probes = async () => (await localCalls(page, 'local_models_overview')).slice(start)
      .map(call => call.args).filter(args => args?.probeHostId || args?.probeLan === true);
    await office.getByRole('button', { name: 'Edit', exact: true }).click();
    await endpoints.getByRole('button', { name: 'Save host', exact: true }).click();
    await expect(endpoints.getByRole('button', { name: 'Save host', exact: true })).toBeHidden();
    await expect.poll(probes).toEqual([{ probeHostId: 'office-studio', probeLan: false }]);

    const enabled = office.getByRole('switch', { name: 'Enable Mac Studio · Office' });
    await enabled.click();
    await expect(office.locator('.lm-status')).toHaveText(/^Disabled · /);
    start = (await localCalls(page, 'local_models_overview')).length;
    await enabled.click();
    await expect.poll(probes).toEqual([{ probeHostId: 'office-studio', probeLan: false }]);

    await panel.getByRole('switch', { name: 'Show HUD in header' }).check();
    await settings(page).getByRole('button', { name: 'Back to the workspace' }).click();
    await monitorTrigger(page).press('Enter');
    const before = await previewSnapshot(page);
    const lan = before.hosts.filter(host => host.scope === 'lan' && host.enabled);
    expect(lan.length).toBeGreaterThan(1);
    const checkedAt = Math.max(...lan.map(host => host.lastCheckedAtMs ?? 0)) + 60_000;
    await page.clock.setFixedTime(checkedAt);
    await monitorPopover(page).getByRole('button', { name: 'Refresh', exact: true }).click();
    await expect.poll(async () => (await previewSnapshot(page)).hosts
      .filter(host => lan.some(previous => previous.id === host.id)).map(host => host.lastCheckedAtMs)).toEqual(lan.map(() => checkedAt));
    expect(await localCalls(page, 'local_monitor_refresh')).toHaveLength(1);
  });

  test('tests, saves, disables, re-enables and removes a LAN host and rejects a metadata address', async ({ page }) => {
    await page.goto('/');
    const panel = await openLocalModels(page);
    const hosts = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const connect = hosts.getByRole('button', { name: 'Connect LAN computer' });
    const url = hosts.getByRole('textbox', { name: 'Host IP / URL' });
    const testConnection = hosts.getByRole('button', { name: 'Test connection' });
    const save = hosts.getByRole('button', { name: 'Save host' });
    const name = 'Editing workstation';
    const host = hosts.getByRole('listitem').filter({ hasText: name });
    await connect.click();
    await hosts.getByRole('textbox', { name: 'Name', exact: true }).fill(name);
    await url.fill('169.254.169.254');
    await testConnection.click();
    await expect(url).toBeFocused();
    await expect(url).toHaveAttribute('aria-invalid', 'true');
    await expect(url).toHaveAccessibleDescription(/cloud metadata addresses cannot be used/);
    await save.click();
    await expect(url).toBeFocused();
    await expect(host).toHaveCount(0);

    await url.fill('192.168.1.50');
    await expect(url).toHaveAttribute('aria-invalid', 'false');
    const runtime = hosts.getByRole('combobox', { name: 'Runtime' });
    await expect(runtime).toHaveValue('ollama');
    await expect(url).toHaveAccessibleDescription(/LAN · http:\/\/192\.168\.1\.50:11434/);
    await runtime.selectOption('mlx');
    await expect(url).toHaveValue('192.168.1.50');
    await expect(url).toHaveAccessibleDescription(/LAN · http:\/\/192\.168\.1\.50:8080/);
    await testConnection.click();
    await expect(hosts.locator('[data-lm-form-feedback]')).toContainText('Connected · 3 ms · 0.28.3');
    await runtime.selectOption('ollama');
    await testConnection.click();
    await expect(hosts.locator('[data-lm-form-feedback]')).toContainText('Connected · 3 ms · 0.12.3');
    await save.click();
    await expect(connect).toHaveAttribute('aria-expanded', 'false');
    await expect(host.getByText('LAN', { exact: true })).toBeVisible();
    await expect(host.getByText('http://192.168.1.50:11434', { exact: true })).toBeVisible();
    const toggle = host.getByRole('switch', { name: `Enable ${name}` });
    await expect(toggle).toBeChecked();
    await toggle.click();
    await expect(toggle).not.toBeChecked();
    await expect(host.locator('.lm-status')).toHaveText(/^Disabled · /);
    await toggle.click();
    await expect(toggle).toBeChecked();
    await expect(host.locator('.lm-status')).toHaveText(/^Connected · /);
    await host.getByRole('button', { name: 'Remove', exact: true }).click();
    await host.getByRole('button', { name: 'Confirm remove' }).click();
    await expect(host).toHaveCount(0);
  });

  test('identifies a saved host only for a connection test against its unchanged endpoint', async ({ page }) => {
    await observeLocalCommands(page);
    await page.goto('/?localModels=host-save-cleanup-warning');
    const panel = await openLocalModels(page);
    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const saved = (await previewSnapshot(page)).hosts.find(host => host.id === 'office-studio')!;
    expect(saved.hasApiKey).toBe(true);
    await endpoints.getByRole('listitem').filter({ hasText: saved.name }).getByRole('button', { name: 'Edit', exact: true }).click();
    const testConnection = endpoints.getByRole('button', { name: 'Test connection' });
    const feedback = endpoints.locator('[data-lm-form-feedback]');
    await testConnection.click();
    await expect(feedback).toContainText('Connected');
    const testCalls = () => localCalls(page, 'local_models_test_host');
    const unchanged = (await testCalls()).at(-1)?.args;
    expect(unchanged).toMatchObject({ hostId: saved.id, originHostId: saved.id, input: { id: saved.id, url: saved.url } });
    expect(unchanged?.input).not.toHaveProperty('apiKey', expect.any(String));
    expect(unchanged?.input).not.toHaveProperty('clearApiKey', true);

    const clearKey = endpoints.getByRole('checkbox', { name: 'Remove saved API key' });
    await clearKey.check();
    await testConnection.click();
    await expect(feedback).toContainText('Connected');
    expect((await testCalls()).at(-1)?.args).toMatchObject({
      hostId: saved.id, originHostId: saved.id, input: { id: saved.id, clearApiKey: true },
    });
    await endpoints.getByLabel(/^API key/).fill('replacement-preview-key');
    await testConnection.click();
    await expect(feedback).toContainText('Connected');
    const replacement = (await testCalls()).at(-1)?.args;
    expect(replacement).toMatchObject({
      hostId: saved.id, originHostId: saved.id, input: { id: saved.id, apiKey: 'replacement-preview-key' },
    });
    expect(replacement?.input).not.toHaveProperty('clearApiKey', true);
    await endpoints.getByLabel(/^API key/).clear();

    const retarget = 'http://192.168.1.50:11434';
    await endpoints.getByRole('textbox', { name: 'Host IP / URL' }).fill(retarget);
    await testConnection.click();
    await expect(feedback).toContainText('Connected');
    const retargeted = (await testCalls()).at(-1)?.args;
    expect(retargeted).toMatchObject({ originHostId: saved.id, input: { url: retarget } });
    expect(retargeted?.hostId).toBeUndefined();
    expect((retargeted?.input as { id?: string }).id).toBeUndefined();
    expect(retargeted?.input).not.toHaveProperty('apiKey', expect.any(String));
  });

  test('keeps the host credential cleanup warning visible across refreshes until dismissed', async ({ page }) => {
    await page.goto('/?localModels=host-delete-cleanup-failure');
    const panel = await openLocalModels(page);
    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const office = endpoints.getByRole('listitem').filter({ hasText: 'Mac Studio · Office' });
    await office.getByRole('button', { name: 'Remove', exact: true }).click();
    await office.getByRole('button', { name: 'Confirm remove' }).click();
    await expect(office).toHaveCount(0);
    const warning = endpoints.getByRole('alert');
    await expect(warning).toContainText('Mac Studio · Office · Host settings were saved, but at least one unused credential could not be removed.');
    await expect(warning).toBeVisible();
    const refresh = panel.getByRole('button', { name: 'Refresh MLX trending', exact: true });
    const notice = panel.locator('[data-lm-notice]');
    await refresh.click();
    await expect(notice).toContainText('Updated 8 models.');
    await expect(warning).toBeVisible();
    const local = endpoints.getByRole('listitem').filter({ hasText: 'Local MLX' });
    await local.getByRole('button', { name: 'Test', exact: true }).click();
    await expect(local.getByRole('status')).toContainText('Connected');
    await expect(warning).toBeVisible();
    await endpoints.getByRole('button', { name: 'Dismiss', exact: true }).click();
    await expect(warning).toBeHidden();
    await refresh.click();
    await expect(notice).toContainText('Updated 7 models.');
    await expect(warning).toBeHidden();
  });

  test('closes the add host form on a committed save and shows the credential cleanup warning', async ({ page }) => {
    await page.goto('/?localModels=host-save-cleanup-warning');
    const panel = await openLocalModels(page);
    const endpoints = panel.getByRole('region', { name: 'Local and LAN endpoints' });
    const connect = endpoints.getByRole('button', { name: 'Connect LAN computer' });
    await connect.click();
    await endpoints.getByRole('textbox', { name: 'Name', exact: true }).fill('Studio test host');
    await endpoints.getByRole('textbox', { name: 'Host IP / URL' }).fill('192.168.1.85');
    await endpoints.getByRole('button', { name: 'Save host', exact: true }).click();

    const warning = endpoints.getByRole('alert');
    await expect(warning).toContainText('Host settings were saved, but at least one unused credential could not be removed.');
    await expect(warning).toBeVisible();
    await expect(connect).toHaveAttribute('aria-expanded', 'false');
    await expect(endpoints.getByRole('button', { name: 'Save host', exact: true })).toBeHidden();
    const host = endpoints.getByRole('listitem').filter({ hasText: 'Studio test host' });
    await expect(host).toHaveCount(1);
    await expect(host.getByRole('button', { name: 'Edit', exact: true })).toBeVisible();
    await panel.getByRole('button', { name: 'Refresh MLX trending', exact: true }).click();
    await expect(panel.locator('[data-lm-notice]')).toContainText('Updated 8 models.');
    await expect(warning).toBeVisible();
    await endpoints.getByRole('button', { name: 'Dismiss', exact: true }).click();
    await expect(warning).toBeHidden();
  });

  test('opens the header HUD at full opacity on its first animation frame', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await page.goto('/');
    const trigger = await enableHeaderMonitor(page);
    await expect(page.locator('html')).toHaveAttribute('data-ready', '');
    const firstFrame = await trigger.evaluate(element => {
      (element as HTMLButtonElement).click();
      const panel = document.getElementById('local-monitor-popover')!;
      const starts = panel.getAnimations().map(animation => (animation.effect as KeyframeEffect).getKeyframes()[0]?.opacity ?? 1);
      return new Promise(resolve => requestAnimationFrame(() => resolve({ starts, opacity: getComputedStyle(panel).opacity })));
    });
    await expect(monitorPopover(page)).toBeVisible();
    expect(firstFrame).toEqual({ starts: [1], opacity: '1' });
  });

  test('keeps the header HUD and pinned monitor independent and unpins from the header', async ({ page }) => {
    await page.goto('/');
    const panel = await openLocalModels(page);
    const toggle = panel.getByRole('switch', { name: 'Show HUD in header' });
    const back = settings(page).getByRole('button', { name: 'Back to the workspace' });
    const trigger = monitorTrigger(page);
    const popup = page.getByRole('region', { name: 'Pinned Local Models monitor' });
    await expect(toggle).not.toBeChecked();
    await panel.getByRole('button', { name: 'Pin Monitor', exact: true }).click();
    await expect(panel.getByRole('button', { name: 'Unpin Monitor', exact: true })).toBeEnabled();
    await expect(toggle).not.toBeChecked();
    await back.click();
    await expect(popup).toBeVisible();
    await expect(trigger).toBeHidden();

    await openLocalModels(page);
    await toggle.click();
    await back.click();
    await expect(trigger).toBeVisible();
    await expect(popup).toBeVisible();
    await openLocalModels(page);
    await toggle.click();
    await expect(toggle).not.toBeChecked();
    await expect(panel.getByRole('button', { name: 'Unpin Monitor', exact: true })).toBeEnabled();
    await back.click();
    await expect(trigger).toBeHidden();
    await expect(popup).toBeVisible();

    await openLocalModels(page);
    await toggle.click();
    await back.click();
    await trigger.press('Enter');
    const popover = monitorPopover(page);
    await popover.getByRole('button', { name: 'Unpin popup', exact: true }).click();
    await expect(popup).toBeHidden();
    await expect(popover).toBeHidden();
    await expect(trigger).toBeVisible();
    await expect(trigger).toBeFocused();
    await trigger.press('Enter');
    await expect(popover.getByRole('button', { name: 'Pin popup', exact: true })).toBeVisible();
  });

  test('keeps the header HUD closed on focus and supports Enter, Space, and Escape', async ({ page }) => {
    await page.goto('/');
    const trigger = await enableHeaderMonitor(page);
    const popover = monitorPopover(page);
    await page.clock.install();
    await trigger.focus();
    await expect(trigger).toBeFocused();
    await page.clock.runFor(250);
    await expect(trigger).toHaveAttribute('aria-expanded', 'false');
    await expect(popover).toBeHidden();

    for (const key of ['Enter', 'Space']) {
      await page.keyboard.press(key);
      await expect(trigger).toHaveAttribute('aria-expanded', 'true');
      await expect(popover).toBeVisible();
      await page.keyboard.press('Tab');
      await expect(popover.locator('.local-monitor-body')).toBeFocused();
      await page.keyboard.press('Escape');
      await expect(trigger).toHaveAttribute('aria-expanded', 'false');
      await expect(popover).toBeHidden();
      await expect(trigger).toBeFocused();
    }
  });

  test('keeps the enlarged HUD inside a narrow header without shifting neighboring controls', async ({ page }) => {
    await page.setViewportSize({ width: 1000, height: 800 });
    await page.addInitScript(() => {
      localStorage.setItem('pandacode.uiScale', '1.6');
      localStorage.setItem('pandacode.preview.agents-dock', JSON.stringify({
        enabled: true, keepOnScreen: true, pinned: false,
      }));
    });
    await page.goto('/');
    const trigger = await enableHeaderMonitor(page);
    await expect(page.locator('html')).toHaveCSS('--ui-scale', '1.6');
    const header = page.locator('.workspace-header');
    const actions = header.locator('.header-actions');
    const agents = page.locator('#agents-dock-host');
    await expect(actions).toBeVisible();
    await expect(agents.getByRole('button', { name: 'Running agents, 3 active', exact: true })).toBeVisible();
    const snapshot = await previewSnapshot(page);
    const readouts = [
      { text: '41% RAM', status: 'idle', tokensPerSec: 0, stalled: false },
      { text: 'Sampling…', status: 'generating', tokensPerSec: 0, stalled: false },
      { text: '8.3 tok/s est.', status: 'generating', tokensPerSec: 8.3, stalled: false },
      { text: '123.4 tok/s est.', status: 'generating', tokensPerSec: 123.4, stalled: false },
      { text: 'Stalled · 0.0 tok/s', status: 'generating', tokensPerSec: 0, stalled: true },
      { text: '1234.5 tok/s', status: 'idle', tokensPerSec: 1234.5, stalled: false },
    ] as const;
    let baseline: { actions: number; agents: number } | undefined;
    for (const [index, { text, ...telemetry }] of readouts.entries()) {
      const last = telemetry.status === 'idle' && telemetry.tokensPerSec > 0;
      await page.evaluate(next => {
        (window as unknown as LocalPreview).__previewEmit('local-monitor-changed', next);
      }, {
        ...snapshot, updatedAtMs: snapshot.updatedAtMs + index + 1,
        telemetry: { ...snapshot.telemetry, ...telemetry, tokensPerSecEstimated: !last },
      });
      await expect(trigger).toHaveAccessibleName('Local models monitor');
      await expect(trigger).toHaveAttribute('title', last ? 'Last turn · ' + text : text);
      await expect(trigger.locator('.local-monitor-number')).toHaveText(text);
      const hud = (await trigger.boundingBox())!;
      const frame = (await header.boundingBox())!;
      expect(hud.x + hud.width, text).toBeLessThanOrEqual(Math.min(frame.x + frame.width, 1000));
      if (last) {
        const badge = trigger.getByText('Last', { exact: true });
        await expect(badge).toBeVisible();
        const box = (await badge.boundingBox())!;
        expect(box.x + box.width).toBeLessThanOrEqual(hud.x + hud.width);
        expect(await badge.evaluate(element => element.scrollWidth <= element.clientWidth)).toBe(true);
      }
      const x = { actions: (await actions.boundingBox())!.x, agents: (await agents.boundingBox())!.x };
      baseline ??= x;
      expect(Math.abs(x.actions - baseline.actions), `.header-actions during ${text}`).toBeLessThanOrEqual(0.5);
      expect(Math.abs(x.agents - baseline.agents), `#agents-dock-host during ${text}`).toBeLessThanOrEqual(0.5);
    }
  });

  test('opens the header HUD with live telemetry and updates it when a model is unloaded', async ({ page }) => {
    await page.goto('/');
    await expect(monitorTrigger(page)).toBeHidden();
    const trigger = await enableHeaderMonitor(page);
    await trigger.press('Enter');
    const popover = monitorPopover(page);
    const telemetry = popover.getByRole('region', { name: 'Inference telemetry' });
    const rate = telemetry.locator('.local-monitor-speed strong');
    await expect(rate).toHaveText('68.4');
    await expect(telemetry.locator('.local-monitor-speed')).toHaveText('68.4 tok/s est.');
    const sparkline = telemetry.locator('svg.local-monitor-sparkline path.local-monitor-sparkline-line');
    await expect(sparkline).toHaveAttribute('d', /^M.* L/);
    await expect(telemetry.getByText('TTFT', { exact: true })).toBeVisible();
    await expect(telemetry.getByText('142 ms', { exact: true })).toBeVisible();
    await expect(telemetry.getByText('Prompt', { exact: true })).toBeVisible();
    await expect(telemetry.getByText('910 tok/s', { exact: true })).toBeVisible();
    await expect(popover.getByRole('meter', { name: 'Unified memory' })).toHaveAttribute('aria-valuenow', '41');
    const loaded = popover.getByRole('region', { name: 'Loaded models' });
    await expect(loaded.getByRole('listitem')).toHaveCount(2);
    await loaded.getByRole('button', { name: 'Unload Qwen3-Coder 30B A3B from Local MLX' }).click();
    await expect(loaded.getByRole('listitem')).toHaveCount(1);
    await expect(loaded).toContainText('Qwen2.5-Coder 7B');
    await expect(rate).toHaveText('—');
    await expect(sparkline).toHaveAttribute('d', 'M2 30H118');
    await expect(monitorTrigger(page)).toHaveAccessibleName('Local models monitor');
    await expect(monitorTrigger(page)).toHaveAttribute('title', '41% RAM');
  });

  test('keeps a hover-open HUD open after a click and closes it on the next click', async ({ page }) => {
    await page.clock.install();
    await page.goto('/');
    await hoverHeaderMonitor(page);
    const trigger = monitorTrigger(page);
    const popover = monitorPopover(page);
    await trigger.click();
    await page.mouse.move(0, 0);
    await page.clock.runFor(200);
    await expect(trigger).toHaveAttribute('aria-expanded', 'true');
    await expect(popover).toBeVisible();
    await trigger.click();
    await expect(trigger).toHaveAttribute('aria-expanded', 'false');
    await expect(popover).toBeHidden();
  });

  test('shows the LAN MLX model as managed on its host and allows unloading local models', async ({ page }) => {
    await page.goto('/?localModels=lan-mlx');
    const trigger = await enableHeaderMonitor(page);
    await trigger.press('Enter');
    const loaded = monitorPopover(page).getByRole('region', { name: 'Loaded models' });
    await expect(loaded.getByRole('listitem')).toHaveCount(3);
    const lan = loaded.getByRole('listitem').filter({ hasText: 'LAN Qwen2.5-Coder 14B' });
    await expect(lan.getByText('Managed on host', { exact: true })).toBeVisible();
    await expect(lan.getByRole('button', { name: /^Unload/ })).toHaveCount(0);
    await expect(loaded.getByRole('button', { name: 'Unload Qwen3-Coder 30B A3B from Local MLX' })).toBeEnabled();
    await expect(loaded.getByRole('button', { name: 'Unload Qwen2.5-Coder 7B from Local Ollama' })).toBeEnabled();
  });

  test('shows the full local command before approval and gates approval of a collapsed group', async ({ page }) => {
    await page.goto('/');
    const request = 'Allow local agent to run: printf \'<ready>\'\ncwd: /workspace/example';
    await page.evaluate(async text => {
      const approvalBarPath = '/src/approval-bar.ts';
      const { approvalBarHtml } = await import(approvalBarPath);
      const options = { busy: () => false, expanded: false, reviewed: false };
      const local = { id: 'local-command', text };
      const group = [local, { id: 'other-request', text: 'Continue?' }];
      const fixture = document.createElement('div');
      fixture.innerHTML = approvalBarHtml([local], options)
        + approvalBarHtml(group, options)
        + approvalBarHtml(group, { ...options, expanded: true });
      document.body.append(fixture);
    }, request);
    const single = page.getByRole('region', { name: 'Approval needed', exact: true });
    const detail = single.locator('pre');
    await expect(detail).toHaveAccessibleName('Full approval request');
    expect(await detail.textContent()).toBe(request);
    await expect(single.getByRole('button', { name: 'Approve', exact: true })).toBeDisabled();
    await expect(single.getByRole('button', { name: 'Deny', exact: true })).toBeEnabled();
    const groups = page.getByRole('region', { name: '2 approvals needed', exact: true });
    await expect(groups.nth(0).getByRole('button', { name: 'Approve all', exact: true })).toBeDisabled();
    await expect(groups.nth(1).locator('pre')).toHaveText(request);
    await expect(groups.nth(1).getByRole('button', { name: 'Approve all', exact: true })).toBeDisabled();
    await expect(groups.nth(1).getByRole('button', { name: 'Mark 2 requests reviewed' })).toBeEnabled();
  });

  test('chains mouse-wheel scrolling from a command detail to the grouped approval list', async ({ page }) => {
    await page.setViewportSize({ width: 860, height: 580 });
    await page.goto('/');
    const tall = ['Review the proposed command', ...Array.from({ length: 40 }, (_, index) => `Command line ${index + 1}`)].join('\n');
    await emitLocalApprovals(page, 0, 1, tall);
    const bar = page.locator('#approval-bar');
    await expect(bar.getByRole('region', { name: 'Approval needed', exact: true })).toBeVisible();
    await emitLocalApprovals(page, 1, 6);
    const list = bar.getByRole('list', { name: 'Pending approval requests' });
    await expect(list.getByRole('listitem')).toHaveCount(7);
    const detail = list.locator('.approval-full').first();
    await expect(detail).toBeInViewport({ ratio: 1 });
    expect(await detail.evaluate(element => element.scrollHeight > element.clientHeight)).toBe(true);
    expect(await list.evaluate(element => element.scrollHeight > element.clientHeight)).toBe(true);
    await detail.evaluate(element => { element.scrollTop = element.scrollHeight; });
    await detail.hover();
    expect(await list.evaluate(element => element.scrollTop)).toBe(0);
    await page.mouse.wheel(0, 180);
    await expect.poll(() => list.evaluate(element => element.scrollTop)).toBeGreaterThan(0);
  });

  test('keeps bulk approval actions onscreen and preserves scroll and focus when new requests arrive', async ({ page }) => {
    await page.setViewportSize({ width: 860, height: 580 });
    await page.goto('/');
    const bar = page.locator('#approval-bar');
    await emitLocalApprovals(page, 0, 1);
    await expect(bar.getByRole('region', { name: 'Approval needed', exact: true })).toBeVisible();
    await emitLocalApprovals(page, 1, 11);
    const group = bar.getByRole('region', { name: '12 approvals needed', exact: true });
    const list = group.locator('.approval-list');
    await expect(list.getByRole('listitem')).toHaveCount(12);
    await expect(list).toHaveCSS('overflow-y', 'auto');
    const approve = group.getByRole('button', { name: 'Approve all', exact: true });
    const deny = group.getByRole('button', { name: 'Deny all', exact: true });
    await expect(approve).toBeDisabled();
    await expect(deny).toBeEnabled();
    for (const action of [approve, deny]) await expect(action).toBeInViewport({ ratio: 1 });
    expect(await list.evaluate(element => element.scrollHeight > element.clientHeight)).toBe(true);
    await list.evaluate(element => { element.scrollTop = element.scrollHeight; });
    await expect.poll(() => list.evaluate(element => element.scrollTop)).toBeGreaterThan(0);
    await expect(list.getByRole('listitem').last()).toBeInViewport({ ratio: 1 });
    for (const action of [approve, deny]) await expect(action).toBeInViewport({ ratio: 1 });

    const readingList = page.getByRole('list', { name: 'Pending approval requests' });
    const request = readingList.getByRole('listitem').filter({ hasText: "printf '11'" })
      .getByLabel('Full approval request');
    await request.focus();
    await expect(request).toBeFocused();
    const before = await readingList.evaluate(element => ({
      top: element.scrollTop, bottom: element.scrollHeight - element.clientHeight,
    }));
    expect(before.top).toBeGreaterThan(0);
    expect(Math.abs(before.top - before.bottom)).toBeLessThan(1);
    await emitLocalApprovals(page, 12, 1);
    await expect(readingList.getByRole('listitem')).toHaveCount(13);
    await expect(request).toBeFocused();
    const after = await readingList.evaluate(element => element.scrollTop);
    expect(Math.abs(after - before.top)).toBeLessThan(1);
  });

  test('requires viewport review and fresh acknowledgement before approving a batch with a new arrival', async ({ page }) => {
    await observeLocalCommands(page);
    await page.setViewportSize({ width: 860, height: 580 });
    await page.goto('/');
    const bar = page.locator('#approval-bar');
    await emitLocalApprovals(page, 0, 1);
    await expect(bar.getByRole('region', { name: 'Approval needed', exact: true })).toBeVisible();
    await emitLocalApprovals(page, 1, 7);
    const list = bar.getByRole('list', { name: 'Pending approval requests' });
    await expect(list.getByRole('listitem')).toHaveCount(8);
    const approve = bar.getByRole('button', { name: 'Approve all', exact: true });
    const review = bar.getByRole('button', { name: /^Mark \d+ requests reviewed$/ });
    await expect(list.getByRole('listitem').last().locator('.approval-summary')).not.toBeInViewport();
    await expect(approve).toBeDisabled();
    await approve.dispatchEvent('click');
    expect(await localCalls(page, 'respond_approval')).toEqual([]);
    await review.click();
    await expect.poll(() => list.evaluate(element => element.scrollTop)).toBeGreaterThan(0);
    await expect(approve).toBeDisabled();

    for (let attempt = 0; attempt < 8 && await review.isVisible(); attempt++) await review.click();
    await expect(approve).toBeEnabled();
    await approve.focus();
    await expect(approve).toBeFocused();
    await approve.evaluate(button => {
      const browser = window as unknown as LocalPreview;
      const sessionId = document.querySelector('#prompt')!.getAttribute('data-session-id');
      browser.__previewEmit('agent-event', {
        sessionId, kind: 'approval', requestId: 'short-window-8',
        text: "Allow local agent to run: printf '8'\ncwd: /workspace/example",
      });
      button.dispatchEvent(new MouseEvent('click', { bubbles: true }));
    });
    await expect(list.getByRole('listitem')).toHaveCount(9);
    await expect(approve).toBeDisabled();
    await page.keyboard.press('Enter');
    await approve.dispatchEvent('click');
    expect(await localCalls(page, 'respond_approval')).toEqual([]);

    // If the disabled Approve button handed focus to the group toggle, Enter collapsed it.
    const groupToggle = bar.getByRole('button', { name: /^9 approvals needed/ });
    if (await groupToggle.getAttribute('aria-expanded') === 'false') await groupToggle.click();
    const finalSummary = list.getByRole('listitem').last().locator('.approval-summary');
    await finalSummary.scrollIntoViewIfNeeded();
    await expect(finalSummary).toBeInViewport({ ratio: 1 });
    await expect(approve).toBeDisabled();
    for (let attempt = 0; attempt < 9 && await review.isVisible(); attempt++) await review.click();
    await expect(approve).toBeEnabled();
    await page.evaluate(() => { (window as unknown as LocalPreview).__localTest.holdApproval = true; });
    await approve.click();
    await expect.poll(async () => (await localCalls(page, 'respond_approval')).length).toBe(1);
    await emitLocalApprovals(page, 9, 1);
    await expect(list.getByRole('listitem')).toHaveCount(10);
    await page.evaluate(() => (window as unknown as LocalPreview).__localTest.releaseApproval!());
    await expect.poll(async () => (await localCalls(page, 'respond_approval')).length).toBe(9);
    await expect(bar.getByRole('region', { name: 'Approval needed', exact: true })).toContainText("printf '9'");
    const approved = await localCalls(page, 'respond_approval');
    expect(approved.map(call => call.args?.requestId)).toEqual(Array.from({ length: 9 }, (_, index) => `short-window-${index}`));
    expect(approved.every(call => call.args?.approved === true)).toBe(true);
  });

  test('expands the group and preserves keyboard focus when a second approval arrives', async ({ page }) => {
    await page.setViewportSize({ width: 860, height: 580 });
    await page.goto('/');
    await emitLocalApprovals(page, 0, 1);
    const bar = page.locator('#approval-bar');
    const firstRequest = bar.getByRole('listitem').filter({ hasText: "printf '0'" }).getByLabel('Full approval request');
    await expect(bar.getByRole('region', { name: 'Approval needed', exact: true })).toBeVisible();
    await firstRequest.focus();
    await expect(firstRequest).toBeFocused();
    await emitLocalApprovals(page, 1, 1);

    const group = bar.getByRole('region', { name: '2 approvals needed', exact: true });
    await expect(group.getByRole('button', { name: /^2 approvals needed/ })).toHaveAttribute('aria-expanded', 'true');
    await expect(group.getByRole('list', { name: 'Pending approval requests' }).getByRole('listitem')).toHaveCount(2);
    await expect(firstRequest).toBeFocused();
  });

  test('shows visible code points for bidi and zero-width characters in an approval preview', async ({ page }) => {
    await page.goto('/');
    await emitLocalApprovals(page, 0, 1, 'Edit \u202Eexample\u200B\u3164\u{E0100}.ts');
    const detail = page.locator('#approval-bar pre.approval-full');
    await expect(detail).toBeVisible();
    await expect(detail).toHaveText('Edit ⟦U+202E⟧example⟦U+200B⟧⟦U+3164⟧⟦U+E0100⟧.ts');
  });

  test('shows the full text of an ellipsized single-line edit request', async ({ page }) => {
    await page.setViewportSize({ width: 860, height: 580 });
    await page.goto('/');
    const request = `Edit src/example.ts with ${'replacement text '.repeat(18)}and keep the final marker`;
    await emitLocalApprovals(page, 0, 1, request);
    const bar = page.locator('#approval-bar');
    await expect(bar.locator('.approval-summary')).toHaveText(/…$/);
    const detail = bar.locator('pre.approval-full');
    await expect(detail).toBeInViewport({ ratio: 1 });
    expect(await detail.textContent()).toBe(request);
    expect(await detail.evaluate(element => element.scrollWidth <= element.clientWidth
      && element.scrollHeight <= element.clientHeight)).toBe(true);
    await expect(bar.getByRole('button', { name: 'Approve', exact: true })).toBeEnabled();
  });

  test('requires contiguous coverage before approving a clipped individual request', async ({ page }) => {
    await observeLocalCommands(page);
    await page.setViewportSize({ width: 860, height: 740 });
    await page.goto('/');
    const request = ['Allow local agent to run: printf', ...Array.from({ length: 95 }, (_, index) => `  review line ${index}`)].join('\n');
    await emitLocalApprovals(page, 0, 1, request);
    const bar = page.locator('#approval-bar');
    const detail = bar.locator('pre.approval-full');
    const approve = bar.getByRole('button', { name: 'Approve', exact: true });
    const deny = bar.getByRole('button', { name: 'Deny', exact: true });
    await expect(detail).toBeInViewport({ ratio: 1 });
    const initial = await detail.evaluate(element => ({ top: element.scrollTop, height: element.scrollHeight }));
    expect(initial.top).toBe(0);
    expect(initial.height).toBeGreaterThan(1_000);
    await expect(approve).toBeDisabled();
    await expect(deny).toBeEnabled();
    await detail.evaluate(element => element.scrollTo({ top: element.scrollHeight, behavior: 'instant' }));
    await expect.poll(() => detail.evaluate(element => element.scrollHeight - element.clientHeight - element.scrollTop)).toBeLessThanOrEqual(2);
    await expect(approve).toBeDisabled();
    await expect(deny).toBeEnabled();
    await approve.dispatchEvent('click');
    expect(await localCalls(page, 'respond_approval')).toEqual([]);

    const review = bar.getByRole('button', { name: 'Scroll to review' });
    await expect(review).toHaveClass('approval-review-btn');
    await expect(bar.locator('[style]')).toHaveCount(0);
    await review.click();
    await expect(detail).toBeFocused();
    await scrollApprovalContinuously(detail);
    await expect(approve).toBeEnabled();
    await approve.click();
    await expect.poll(async () => (await localCalls(page, 'respond_approval')).map(call => call.args)).toEqual([
      expect.objectContaining({ requestId: 'short-window-0', approved: true }),
    ]);
  });

  test('requires contiguous review of a clipped command and focuses Approve all after acknowledgement', async ({ page }) => {
    await observeLocalCommands(page);
    await page.setViewportSize({ width: 860, height: 580 });
    await page.goto('/');
    const bar = page.locator('#approval-bar');
    const tall = ['Allow local agent to run: printf', ...Array.from({ length: 60 }, (_, index) => `  expected output ${index}`), 'cwd: /workspace/example'].join('\n');
    await emitLocalApprovals(page, 0, 1, tall);
    await expect(bar.getByRole('region', { name: 'Approval needed', exact: true })).toBeVisible();
    await emitLocalApprovals(page, 1, 1);
    const list = bar.getByRole('list', { name: 'Pending approval requests' });
    const tallRow = list.getByRole('listitem').first();
    const details = tallRow.getByLabel('Full approval request');
    const approve = bar.getByRole('button', { name: 'Approve all', exact: true });
    const review = bar.getByRole('button', { name: 'Mark 2 requests reviewed', exact: true });
    await expect(tallRow.locator('.approval-summary')).toBeInViewport({ ratio: 1 });
    const unreadPixels = () => details.evaluate(element => element.scrollHeight - element.clientHeight - element.scrollTop);
    expect(await unreadPixels()).toBeGreaterThan(2);
    await review.click();
    await expect(details).toBeFocused();
    await expect(details).toBeInViewport({ ratio: 1 });
    expect(await unreadPixels()).toBeGreaterThan(2);
    await expect(approve).toBeDisabled();
    await approve.dispatchEvent('click');
    expect(await localCalls(page, 'respond_approval')).toEqual([]);

    // End may animate through the middle and legitimately record every interval.
    await details.evaluate(element => element.scrollTo({ top: element.scrollHeight, behavior: 'instant' }));
    await expect.poll(unreadPixels).toBeLessThanOrEqual(2);
    await review.click();
    await expect(details).toBeFocused();
    await expect.poll(unreadPixels).toBeGreaterThan(2);
    await expect(approve).toBeDisabled();
    await approve.dispatchEvent('click');
    expect(await localCalls(page, 'respond_approval')).toEqual([]);
    await scrollApprovalContinuously(details);
    await expect.poll(unreadPixels).toBeLessThanOrEqual(2);
    await expect(approve).toBeDisabled();
    const shortRow = list.getByRole('listitem').nth(1);
    const shortDetails = shortRow.getByLabel('Full approval request');
    await shortDetails.scrollIntoViewIfNeeded();
    await expect(shortRow.locator('.approval-summary')).toBeInViewport({ ratio: 1 });
    await expect(shortDetails).toBeInViewport({ ratio: 1 });
    await review.click();
    await expect(approve).toBeEnabled();
    await expect(bar.locator('.approval-footer').getByRole('button', { name: 'Approve all', exact: true })).toBeFocused();

    await emitLocalApprovals(page, 2, 1);
    await expect(list.getByRole('listitem')).toHaveCount(3);
    await expect(approve).toBeDisabled();
    await approve.dispatchEvent('click');
    expect(await localCalls(page, 'respond_approval')).toEqual([]);
    await list.getByRole('listitem').first().getByRole('button', { name: 'Deny', exact: true }).click();
    await expect(list.getByRole('listitem')).toHaveCount(2);
    await list.getByRole('listitem').filter({ hasText: "printf '2'" }).getByRole('button', { name: 'Approve', exact: true }).click();
    await expect(bar.getByRole('region', { name: 'Approval needed' })).toContainText("printf '1'");
    expect((await localCalls(page, 'respond_approval')).map(call => call.args)).toEqual([
      expect.objectContaining({ requestId: 'short-window-0', approved: false }),
      expect.objectContaining({ requestId: 'short-window-2', approved: true }),
    ]);
  });

  test('keeps the first command visible when a second approval arrives while the composer has focus', async ({ page }) => {
    await page.setViewportSize({ width: 860, height: 580 });
    await page.goto('/');
    await emitLocalApprovals(page, 0, 1);
    const prompt = page.locator('#prompt');
    const bar = page.locator('#approval-bar');
    const command = bar.getByLabel('Full approval request').filter({ hasText: "printf '0'" });
    await expect(bar.getByRole('region', { name: 'Approval needed', exact: true })).toBeVisible();
    await prompt.focus();
    await command.hover();
    await expect(prompt).toBeFocused();
    await emitLocalApprovals(page, 1, 1);

    const group = bar.getByRole('region', { name: '2 approvals needed', exact: true });
    await expect(group.getByRole('button', { name: /^2 approvals needed/ })).toHaveAttribute('aria-expanded', 'true');
    await expect(group.getByRole('list', { name: 'Pending approval requests' }).getByRole('listitem')).toHaveCount(2);
    await expect(command).toBeInViewport({ ratio: 1 });
    await expect(prompt).toBeFocused();
  });

  test('scales the header monitor popover at 160% and clamps it within the viewport', async ({ page }) => {
    await page.setViewportSize({ width: 1100, height: 800 });
    await page.goto('/');
    const trigger = await enableHeaderMonitor(page);
    await trigger.press('Enter');
    const popover = monitorPopover(page);
    await expect(popover).toBeVisible();
    const width = async () => (await popover.boundingBox())!.width;
    expect(await width()).toBeCloseTo(364, 0);
    await page.evaluate(async () => {
      const sizingPath = '/src/ui-size.ts';
      const { setUiScale } = await import(sizingPath);
      setUiScale(1.6);
    });
    await expect.poll(width).toBeGreaterThan(400);
    const verifyFit = async () => {
      const box = (await popover.boundingBox())!;
      expect(box.x).toBeGreaterThanOrEqual(0);
      expect(box.x + box.width).toBeLessThanOrEqual(page.viewportSize()!.width + 0.5);
      const overflow = await popover.evaluate(element => {
        const body = element.querySelector('.local-monitor-body')!;
        return element.scrollWidth > element.clientWidth || body.scrollWidth > body.clientWidth;
      });
      expect(overflow).toBe(false);
    };
    await verifyFit();
    await page.setViewportSize({ width: 420, height: 740 });
    await expect.poll(width).toBeLessThanOrEqual(404);
    await verifyFit();
  });

  test('keeps the header HUD footer usable at 320 pixels', async ({ page }) => {
    await page.goto('/');
    const trigger = await enableHeaderMonitor(page);
    await page.setViewportSize({ width: 320, height: 740 });
    await trigger.press('Enter');
    const popover = monitorPopover(page);
    const footer = popover.locator('.local-monitor-footer');
    const refresh = footer.getByRole('button', { name: 'Refresh', exact: true });
    const hide = footer.getByRole('button', { name: 'Hide header HUD', exact: true });
    await expect(hide).toBeInViewport({ ratio: 1 });
    const bounds = (await popover.boundingBox())!;
    const button = (await hide.boundingBox())!;
    const firstRow = (await refresh.boundingBox())!;
    expect(button.y).toBeGreaterThan(firstRow.y);
    expect(button.x).toBeGreaterThanOrEqual(bounds.x);
    expect(button.y).toBeGreaterThanOrEqual(bounds.y);
    expect(button.x + button.width).toBeLessThanOrEqual(bounds.x + bounds.width);
    expect(button.y + button.height).toBeLessThanOrEqual(bounds.y + bounds.height);
    await hide.click();
    await expect(popover).toBeHidden();
    await expect(trigger).toBeHidden();
  });

  for (const location of ['header HUD', 'standalone monitor'] as const) {
    test(`updates freshness after an explicit refresh in the ${location}`, async ({ page }) => {
      await page.clock.install();
      const standalone = location === 'standalone monitor';
      await page.goto(standalone ? '/local-monitor.html' : '/');
      if (standalone) await page.getByRole('button', { name: 'Expand monitor' }).click();
      else await (await enableHeaderMonitor(page)).press('Enter');
      const surface = standalone ? page.getByRole('dialog', { name: 'Pinned Local Models monitor' }) : monitorPopover(page);
      const hosts = surface.getByRole('region', { name: 'Connected hosts' });
      const local = hosts.getByRole('listitem').filter({ hasText: 'Local MLX' }).locator('.local-monitor-freshness');
      const office = hosts.getByRole('listitem').filter({ hasText: 'Mac Studio · Office' }).locator('.local-monitor-freshness');
      const refresh = surface.getByRole('button', { name: 'Refresh', exact: true });
      await expect(local).toHaveText('just now');
      await expect(office).toHaveText('3m ago');
      await refresh.click();
      await expect(office).toHaveText('just now');
      await page.clock.fastForward(7_000);
      await expect(local).toHaveText(/^\d+s ago$/);
      await expect(office).toHaveText(/^\d+s ago$/);
      await refresh.click();
      await expect(local).toHaveText('just now');
      await expect(office).toHaveText('just now');
    });
  }

  test('runs freshness ticks only while the header popover or pinned popup is open', async ({ page }) => {
    await page.clock.install();
    await page.goto('/');
    const ticks = await page.evaluateHandle(() => {
      const state = { count: 0 };
      const browserWindow: Window = window;
      const setInterval = browserWindow.setInterval.bind(browserWindow);
      browserWindow.setInterval = (handler, timeout, ...args) => {
        // Count actual callbacks and exclude the workspace's other 1 Hz intervals.
        if (timeout !== 1000 || typeof handler !== 'function' || !new Error().stack?.includes('/src/local-monitor-hud.ts')) {
          return setInterval(handler, timeout, ...args);
        }
        return setInterval((...tickArgs: unknown[]) => {
          state.count++;
          handler(...tickArgs);
        }, timeout, ...args);
      };
      return state;
    });
    const tickCount = () => ticks.evaluate(state => state.count);
    const trigger = await enableHeaderMonitor(page);
    const popover = monitorPopover(page);
    const popup = page.getByRole('region', { name: 'Pinned Local Models monitor' });
    await expect(popover).toBeHidden();
    await expect(popup).toBeHidden();
    await page.clock.runFor(2_100);
    expect(await tickCount()).toBe(0);

    await trigger.press('Enter');
    await expect(popover).toBeVisible();
    await page.clock.runFor(2_100);
    expect(await tickCount()).toBeGreaterThan(0);
    await page.keyboard.press('Escape');
    await expect(popover).toBeHidden();
    const afterClose = await tickCount();
    await page.clock.runFor(2_100);
    expect(await tickCount()).toBe(afterClose);

    await trigger.press('Enter');
    await popover.getByRole('button', { name: 'Pin popup' }).click();
    await expect(popover).toBeHidden();
    await expect(popup).toBeVisible();
    const afterPin = await tickCount();
    await page.clock.runFor(2_100);
    expect(await tickCount()).toBeGreaterThan(afterPin);
    await popup.getByRole('button', { name: 'Unpin popup' }).click();
    await expect(popup).toBeHidden();
    await expect(popover).toBeHidden();
    const afterUnpin = await tickCount();
    await page.clock.runFor(2_100);
    expect(await tickCount()).toBe(afterUnpin);
  });

  test('pins the header HUD as a draggable popup, resizes it, and unpins it', async ({ page }) => {
    await page.goto('/');
    await hoverHeaderMonitor(page);
    const popover = monitorPopover(page);
    await popover.getByRole('button', { name: 'Pin popup' }).click();
    await expect(popover).toBeHidden();

    const popup = page.locator('.local-monitor-floating');
    const compact = popup.getByRole('region', { name: 'Pinned Local Models monitor' });
    const expanded = popup.getByRole('dialog', { name: 'Pinned Local Models monitor' });
    await expect(compact).toContainText('68.4 tok/s est.');
    await expect(popup).toBeVisible();
    const before = (await popup.boundingBox())!;
    const handle = (await compact.locator('[data-monitor-drag]').boundingBox())!;
    const x = handle.x + handle.width / 2;
    const y = handle.y + handle.height / 2;
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x - 90, y - 80, { steps: 5 });
    await page.mouse.up();
    const after = (await popup.boundingBox())!;
    expect(after.x).toBeCloseTo(before.x - 90, 0);
    expect(after.y).toBeCloseTo(before.y - 80, 0);

    const expand = compact.getByRole('button', { name: 'Expand monitor' });
    await expand.click();
    await expect(expanded).toBeVisible();
    await expect(compact).toBeHidden();
    const collapse = expanded.getByRole('button', { name: 'Collapse monitor' });
    await expect(collapse).toBeFocused();
    await collapse.click();
    await expect(expanded).toBeHidden();
    await expect(expand).toBeFocused();
    await compact.getByRole('button', { name: 'Unpin popup' }).click();
    await expect(popup).toBeHidden();
    await expect(monitorTrigger(page)).toBeVisible();
  });

  test('distinguishes sampling, stalled, estimated, exact, and last-turn throughput in the standalone monitor', async ({ page }) => {
    await page.goto('/local-monitor.html');
    const compact = page.getByRole('region', { name: 'Pinned Local Models monitor' });
    const expanded = page.getByRole('dialog', { name: 'Pinned Local Models monitor' });
    let snapshot = await previewSnapshot(page);
    const compactRate = compact.locator('.local-monitor-number').first();
    const expandedRate = expanded.getByRole('region', { name: 'Inference telemetry' }).locator('.local-monitor-speed');
    for (const [status, tokensPerSec, tokensPerSecEstimated, stalled, rate, statusLabel] of [
      ['generating', 0, false, false, 'Sampling…', 'Generating'],
      ['generating', 0, false, true, '0.0 tok/s', 'Stalled'],
      ['generating', 36.5, true, false, '36.5 tok/s est.', 'Generating'],
      ['generating', 36.5, false, false, '36.5 tok/s', 'Generating'],
      ['idle', 36.5, false, false, '36.5 tok/s', 'Loaded'],
    ] as const) {
      const telemetry = { ...snapshot.telemetry, status, tokensPerSec, tokensPerSecEstimated, stalled };
      const last = status === 'idle';
      snapshot = withMonitorPreferences({ ...snapshot, telemetry }, { pinned: true, expanded: false });
      await pushMonitorSnapshot(page, snapshot);
      await expect(compactRate).toHaveText(stalled ? `Stalled · ${rate}` : rate);
      await expect(compact.getByText('Last', { exact: true })).toHaveCount(last ? 1 : 0);
      snapshot = withMonitorPreferences(snapshot, { expanded: true });
      await pushMonitorSnapshot(page, snapshot);
      await expect(expandedRate).toHaveText(last ? /^36\.5 tok\/s\s*Last$/ : rate);
      await expect(expandedRate.getByText('Last', { exact: true })).toHaveCount(last ? 1 : 0);
      await expect(expanded.locator('.local-monitor-status')).toHaveText(statusLabel);
    }
  });

  test('explains a partial host refresh and an unknown server context limit', async ({ page }) => {
    await page.clock.install();
    await page.goto('/local-monitor.html');
    const snapshot = await previewSnapshot(page);
    const now = await page.evaluate(() => Date.now());
    const refreshNote = 'Refresh incomplete. The office host did not respond.';
    const expanded = page.getByRole('dialog', { name: 'Pinned Local Models monitor' });
    const hosts = expanded.getByRole('region', { name: 'Connected hosts' });
    const partialRefresh = {
      ...withMonitorPreferences(snapshot, { pinned: true, expanded: true }),
      lastCheckedAtMs: now,
      refreshIncomplete: true,
      refreshNote,
      hosts: snapshot.hosts.map(host => ({
        ...host,
        reachable: host.id === 'local-ollama' ? false : host.reachable,
        lastError: null,
        lastCheckedAtMs: host.id === 'local-mlx' ? now : host.id === 'office-studio' ? now - 180_000 : null,
      })),
      telemetry: { ...snapshot.telemetry, contextWindow: null, contextUsedTokens: 42, contextTokensEstimated: false },
    };
    await pushMonitorSnapshot(page, partialRefresh);
    await expect(hosts.getByRole('status')).toHaveText(refreshNote);
    await expect(hosts.getByRole('listitem').filter({ hasText: 'Local MLX' })).toContainText('just now');
    await expect(hosts.getByRole('listitem').filter({ hasText: 'Mac Studio · Office' })).toContainText('3m ago');
    await expect(hosts.getByRole('listitem').filter({ hasText: 'Local Ollama' }).getByText('Unchecked', { exact: true })).toBeVisible();
    await expect(expanded.getByText('42 tokens · server limit unknown', { exact: true })).toBeVisible();
    await expect(expanded.getByRole('meter', { name: 'Context window' })).toHaveCount(0);
    await pushMonitorSnapshot(page, { ...partialRefresh, refreshNote: null });
    await expect(hosts.getByRole('status')).toHaveText('Refresh incomplete. Some hosts may show older readings.');
  });

  test('reports unchecked, offline, stale, mixed, unsupported, and confirmed empty model residency', async ({ page }) => {
    await page.setViewportSize({ width: 364, height: 760 });
    await page.clock.install();
    await page.goto('/local-monitor.html');
    const snapshot = await previewSnapshot(page);
    const office = snapshot.hosts.find(host => host.id === 'office-studio')!;
    const unchecked = { ...office, reachable: false, lastCheckedAtMs: null, lastError: null, loadedModelCount: 0 };
    const empty = {
      ...withMonitorPreferences(snapshot, { pinned: true, expanded: true }),
      loadedModels: [],
      hosts: [unchecked],
    };
    await pushMonitorSnapshot(page, empty);
    const monitor = page.getByRole('dialog', { name: 'Pinned Local Models monitor' });
    const hosts = monitor.getByRole('region', { name: 'Connected hosts' });
    const host = hosts.getByRole('listitem').filter({ hasText: office.name });
    const loaded = monitor.getByRole('region', { name: 'Loaded models' });
    await expect(host).toHaveAttribute('title', `${office.name} · Unchecked · Residency unchecked`);
    await expect(host.getByText('Unchecked', { exact: true })).toBeVisible();
    await expect(loaded.getByText('Not checked yet · click Refresh', { exact: true })).toBeVisible();
    await expect(loaded.getByText('No models loaded', { exact: true })).toHaveCount(0);
    await page.clock.runFor(1_100);
    await expect(host.getByText('Unchecked', { exact: true })).toBeVisible();

    const checkedAt = await page.evaluate(() => Date.now());
    const offline = { ...unchecked, lastCheckedAtMs: checkedAt, lastError: 'Connection refused' };
    await pushMonitorSnapshot(page, { ...empty, hosts: [offline] });
    await expect(host).toHaveAttribute('title', `${office.name} · Offline · Residency unavailable`);
    await expect(host.getByText('Offline', { exact: true })).toBeVisible();
    await expect(host.locator('.local-monitor-freshness')).toHaveText('just now');
    await expect(host.locator('.local-monitor-host-residency')).toHaveText('Residency unavailable');
    await expect(loaded.getByText('Loaded models unavailable · hosts offline', { exact: true })).toBeVisible();

    const reachable = { ...unchecked, reachable: true, lastCheckedAtMs: checkedAt, latencyMs: null, residencyStale: false };
    const stale = { ...reachable, residencyStale: true };
    await pushMonitorSnapshot(page, { ...empty, hosts: [stale] });
    await expect(host).toHaveAttribute('title', `${office.name} · Connected · Residency check failed`);
    await expect(host.getByText('Connected', { exact: true })).toBeVisible();
    await expect(host.locator('.local-monitor-freshness')).toHaveText('just now');
    await expect(host.locator('.local-monitor-host-residency')).toContainText('Residency check failed');
    await expect(loaded.getByText('Loaded models unavailable · residency check failed', { exact: true })).toBeVisible();
    await expect(loaded.getByText('No models loaded', { exact: true })).toHaveCount(0);

    const fresh = { ...reachable, id: 'fresh', name: 'Fresh LAN host' };
    await pushMonitorSnapshot(page, { ...empty, hosts: [stale, { ...offline, id: 'offline', name: 'Offline LAN host' }, fresh] });
    await expect(hosts.getByRole('listitem').filter({ hasText: fresh.name })).toHaveAttribute('title', `${fresh.name} · Connected · 0 loaded`);
    await expect(loaded.getByText('Loaded model readings incomplete', { exact: true })).toBeVisible();

    const openAi = { ...fresh, runtime: 'openai' as const, name: 'OpenAI-compatible host', residencySupported: false };
    await pushMonitorSnapshot(page, { ...empty, hosts: [openAi] });
    await expect(hosts.getByRole('listitem').filter({ hasText: openAi.name }).locator('.local-monitor-host-residency')).toContainText('Residency unavailable');
    await expect(loaded.getByText('Loaded model residency unavailable', { exact: true })).toBeVisible();
    await expect(loaded.getByText('No models loaded', { exact: true })).toHaveCount(0);

    const unmanaged = { ...openAi, runtime: 'mlx' as const, id: 'unmanaged-mlx', name: 'Unmanaged LAN MLX' };
    for (const unsupported of [openAi, unmanaged]) {
      await pushMonitorSnapshot(page, { ...empty, hosts: [reachable, { ...unsupported, id: 'unsupported' }] });
      const chip = hosts.getByRole('listitem').filter({ hasText: unsupported.name });
      await chip.scrollIntoViewIfNeeded();
      await expect(chip).toBeInViewport({ ratio: 1 });
      await expect(chip.getByText('Connected', { exact: true })).toBeInViewport({ ratio: 1 });
      await expect(chip.getByText('Residency unavailable', { exact: true })).toBeInViewport({ ratio: 1 });
      await expect(chip.locator('.local-monitor-freshness')).toHaveText('just now');
      await expect(loaded.getByText('No loaded models reported · residency unavailable on other hosts', { exact: true })).toBeVisible();
      await expect(loaded.getByText('No models loaded', { exact: true })).toHaveCount(0);
    }
    for (const [connection, seenAt, lastError] of [['Offline', checkedAt, 'Connection refused'], ['Unchecked', null, null]] as const) {
      await pushMonitorSnapshot(page, { ...empty, hosts: [{ ...openAi, reachable: false, lastCheckedAtMs: seenAt, lastError }] });
      const chip = hosts.getByRole('listitem').filter({ hasText: openAi.name });
      await chip.scrollIntoViewIfNeeded();
      await expect(chip.getByText(connection, { exact: true })).toBeInViewport({ ratio: 1 });
      await expect(chip.getByText('Residency unavailable', { exact: true })).toBeInViewport({ ratio: 1 });
      const freshness = chip.locator('.local-monitor-freshness');
      if (seenAt == null) await expect(freshness).toHaveCount(0);
      else await expect(freshness).toHaveText('just now');
    }

    await pushMonitorSnapshot(page, { ...empty, hosts: [reachable, fresh] });
    await expect(loaded.getByText('No models loaded', { exact: true })).toBeVisible();
  });

  test('relabels the context meter when authoritative token usage replaces the estimate', async ({ page }) => {
    await page.goto('/local-monitor.html');
    const snapshot = await previewSnapshot(page);
    const current = withMonitorPreferences(snapshot, { pinned: true, expanded: true });
    const telemetry = { ...current.telemetry, contextWindow: 10_000, contextUsedTokens: 2_000, contextTokensEstimated: true };
    await pushMonitorSnapshot(page, { ...current, telemetry });
    const expanded = page.getByRole('dialog', { name: 'Pinned Local Models monitor' });
    const estimated = expanded.getByRole('meter', { name: 'Context window (est.)', exact: true });
    await expect(estimated).toBeVisible();
    await expect(estimated).toHaveAttribute('aria-valuetext', '2,000 of 10,000 tokens');
    const amount = expanded.locator('.local-monitor-context .local-monitor-number');
    await expect(amount).toHaveText(/^~/);
    await pushMonitorSnapshot(page, { ...current, telemetry: { ...telemetry, contextTokensEstimated: false, contextUsedTokens: 2_500 } });
    await expect(estimated).toHaveCount(0);
    const exact = expanded.getByRole('meter', { name: 'Context window', exact: true });
    await expect(exact).toHaveAttribute('aria-valuenow', '25');
    await expect(exact).toHaveAttribute('aria-valuetext', '2,500 of 10,000 tokens');
    await expect(amount).not.toHaveText(/^~/);
  });

  test('scales Offline and Unchecked host dots and keeps wrapped separators beside their labels', async ({ page }) => {
    await page.setViewportSize({ width: 364, height: 760 });
    await page.goto('/local-monitor.html');
    const snapshot = await previewSnapshot(page);
    const office = snapshot.hosts.find(host => host.id === 'office-studio')!;
    await pushMonitorSnapshot(page, {
      ...withMonitorPreferences(snapshot, { pinned: true, expanded: true }),
      loadedModels: [],
      hosts: [
        { ...office, id: 'offline', name: 'Engineering GPU Inference Workstation Rack A', reachable: false, lastError: 'Connection refused' },
        { ...office, id: 'unchecked', name: 'Engineering GPU Inference Workstation Rack B', reachable: false, lastError: null, lastCheckedAtMs: null },
      ],
    });
    const expanded = page.getByRole('dialog', { name: 'Pinned Local Models monitor' });
    const hosts = expanded.getByRole('region', { name: 'Connected hosts' });
    const offline = hosts.getByRole('listitem').filter({ has: page.getByText('Offline', { exact: true }) });
    const unchecked = hosts.getByRole('listitem').filter({ has: page.getByText('Unchecked', { exact: true }) });
    await expect(offline).toBeVisible();
    await expect(unchecked).toBeVisible();
    const dot = (chip: Locator) => chip.locator('.local-monitor-dot');
    const readDot = (chip: Locator) => dot(chip).evaluate(element => {
      const style = getComputedStyle(element);
      const { width, height } = element.getBoundingClientRect();
      return { color: style.backgroundColor, fontSize: parseFloat(style.fontSize), width, height };
    });
    const danger = await dot(offline).evaluate(element => {
      const probe = document.createElement('span');
      probe.style.color = 'var(--ds-danger)';
      element.parentElement!.append(probe);
      const color = getComputedStyle(probe).color;
      probe.remove();
      return color;
    });
    const normal = await Promise.all([readDot(offline), readDot(unchecked)]);
    expect(normal[0].color).toBe(danger);
    expect(normal[0].color).not.toBe(normal[1].color);

    await page.locator('html').evaluate(element => element.style.setProperty('--ui-scale', '1.6'));
    for (const [index, chip] of [offline, unchecked].entries()) {
      await chip.scrollIntoViewIfNeeded();
      const scaled = await readDot(chip);
      expect(scaled.fontSize / normal[index].fontSize).toBeCloseTo(1.6, 2);
      expect(scaled.width).toBeGreaterThan(normal[index].width);
      expect(scaled.height).toBeGreaterThan(normal[index].height);
      expect(scaled.width / scaled.fontSize).toBeCloseTo(0.64, 2);
      const layout = await chip.evaluate(element => {
        const name = element.querySelector('.local-monitor-host-name')!.getBoundingClientRect();
        const separators = [...element.querySelectorAll('span[aria-hidden="true"]')].filter(span => span.textContent === '·');
        const pairs = separators.map(separator => ({
          mark: separator.getBoundingClientRect(),
          label: separator.nextElementSibling?.getBoundingClientRect(),
        }));
        return {
          count: pairs.length,
          wraps: pairs.some(({ mark }) => mark.top >= name.bottom - 0.5),
          attached: pairs.every(({ mark, label }) => label && mark.right <= label.left + 0.5
            && mark.top < label.bottom && label.top < mark.bottom),
          overflows: element.scrollWidth > element.clientWidth,
        };
      });
      expect(layout).toEqual({ count: index === 0 ? 3 : 2, wraps: true, attached: true, overflows: false });
    }
    expect(await expanded.locator('.local-monitor-body').evaluate(element => element.scrollWidth <= element.clientWidth)).toBe(true);
  });

  test('scales the pinned monitor from Interface Size and retains the size after reload without horizontal overflow', async ({ page, context }) => {
    await page.goto('/');
    const monitor = await context.newPage();
    try {
      await monitor.setViewportSize({ width: 364, height: 760 });
      await monitor.goto('/local-monitor.html');
      await monitor.getByRole('button', { name: 'Expand monitor' }).click();
      const expanded = monitor.getByRole('dialog', { name: 'Pinned Local Models monitor' });
      const status = expanded.locator('.local-monitor-status');
      await expect(status).toHaveText('Generating');
      const font = () => status.evaluate(element => parseFloat(getComputedStyle(element).fontSize));
      expect(await font()).toBeCloseTo(11, 1);
      await expect(expanded.getByRole('meter', { name: 'GPU memory', exact: true })).toHaveCount(0);

      await page.getByRole('button', { name: 'Settings', exact: true }).click();
      await settings(page).getByRole('tab', { name: 'General', exact: true }).click();
      const controls = settings(page).getByRole('group', { name: 'Interface size', exact: true });
      await expect(controls.getByLabel('Current interface size')).toHaveText('100%');
      for (let step = 0; step < 6; step++) {
        await controls.getByRole('button', { name: 'Increase interface size' }).click();
      }
      await expect(controls.getByLabel('Current interface size')).toHaveText('160%');
      const verifySize = async () => {
        await expect(status).toBeVisible();
        await expect.poll(font).toBeCloseTo(17.6, 1);
        const widths = await expanded.evaluate(element => {
          const body = element.querySelector('.local-monitor-body')!;
          return { popup: element.getBoundingClientRect().width, pageOverflows: document.documentElement.scrollWidth > innerWidth,
            bodyOverflows: body.scrollWidth > body.clientWidth };
        });
        expect(widths).toEqual({ popup: 364, pageOverflows: false, bodyOverflows: false });
        const sparkline = expanded.locator('.local-monitor-sparkline');
        await expect(sparkline).toBeVisible();
        expect((await sparkline.boundingBox())!.width).toBeGreaterThanOrEqual(110);
      };
      await verifySize();
      await monitor.reload();
      await verifySize();
    } finally {
      await monitor.close();
    }
  });

  test('keeps the compact stalled readout clear of refresh controls at 288 × 64 and 160% Interface Size', async ({ page }) => {
    await page.setViewportSize({ width: 288, height: 64 });
    await page.addInitScript(() => localStorage.setItem('pandacode.uiScale', '1.6'));
    await page.goto('/local-monitor.html');
    const snapshot = await previewSnapshot(page);
    await pushMonitorSnapshot(page, {
      ...withMonitorPreferences(snapshot, { pinned: true, expanded: false }),
      telemetry: { ...snapshot.telemetry, status: 'generating', stalled: true, tokensPerSec: 0 },
    });
    const compact = page.getByRole('region', { name: 'Pinned Local Models monitor' });
    const readout = compact.locator('.local-monitor-compact-info');
    const status = readout.getByText('Stalled · 0.0 tok/s', { exact: true });
    const refresh = compact.getByRole('button', { name: 'Refresh', exact: true });
    await expect(status).toBeVisible();
    await expect(refresh).toBeInViewport({ ratio: 1 });
    const textLayout = await status.evaluate(element => ({
      fontSize: parseFloat(getComputedStyle(element).fontSize),
      scrollWidth: element.scrollWidth,
      clientWidth: element.clientWidth,
    }));
    expect(textLayout.fontSize).toBeCloseTo(17.6, 1);
    expect(textLayout.scrollWidth).toBeLessThanOrEqual(textLayout.clientWidth);
    expect(await compact.boundingBox()).toMatchObject({ width: 288, height: 64 });
    const left = (await refresh.boundingBox())!.x;
    const bounds = (await readout.boundingBox())!;
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(left);
  });

  test('retains the last-turn context fill while the model is idle', async ({ page }) => {
    await page.goto('/local-monitor.html?localModels=last-turn');
    await page.getByRole('button', { name: 'Expand monitor' }).click();
    const telemetry = page.getByRole('region', { name: 'Inference telemetry' });
    await expect(telemetry.getByText('Last', { exact: true })).toBeVisible();
    const context = telemetry.getByRole('meter', { name: 'Last turn context', exact: true });
    await expect(context).toBeVisible();
    await expect(context).toHaveAttribute('aria-valuenow', '3');
    await expect(context).toHaveAttribute('aria-valuetext', '8,600 of 262,144 tokens');
    await expect(context.locator('.local-monitor-meter-fill')).toBeVisible();
    await expect(telemetry.getByRole('meter', { name: 'Context window', exact: true })).toHaveCount(0);
  });

  test('applies fresh telemetry from an older preference revision without re-enabling the HUD', async ({ page }) => {
    await page.goto('/');
    const trigger = await enableHeaderMonitor(page);
    await trigger.press('Enter');
    await monitorPopover(page).getByRole('button', { name: 'Pin popup' }).click();
    const popup = page.getByRole('region', { name: 'Pinned Local Models monitor' });
    await expect(popup).toContainText('68.4 tok/s');
    const stale = await previewSnapshot(page);
    const panel = await openLocalModels(page);
    const toggle = panel.getByRole('switch', { name: 'Show HUD in header' });
    await toggle.click();
    await expect(toggle).not.toBeChecked();
    await expect(toggle).toBeEnabled();
    await settings(page).getByRole('button', { name: 'Back to the workspace' }).click();
    const disabled = await previewSnapshot(page);
    expect(disabled.preferencesRevision!).toBeGreaterThan(stale.preferencesRevision!);
    expect(stale.preferences.enabled).toBe(true);
    expect(disabled.preferences.enabled).toBe(false);
    await page.evaluate(snapshot => (window as unknown as LocalPreview).__previewEmit('local-monitor-changed', snapshot), {
      ...stale, updatedAtMs: disabled.updatedAtMs + 1,
      telemetry: { ...stale.telemetry, tokensPerSec: 52.9, tokensPerSecEstimated: false },
    });
    await expect(popup).toContainText('52.9 tok/s');
    await expect(trigger).toBeHidden();
  });

  test('keeps light Classic Yellow graph marks and the Generating pulse trough at least 3:1', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await page.addInitScript(() => {
      localStorage.setItem('pandacode.theme', 'light');
      localStorage.setItem('pandacode.palette', JSON.stringify({ accent: { mode: 'classic' } }));
    });
    await page.goto('/local-monitor.html');
    await expect(page.locator('html')).toHaveAttribute('data-theme', 'light');
    await page.getByRole('button', { name: 'Expand monitor' }).click();
    const expanded = page.getByRole('dialog', { name: 'Pinned Local Models monitor' });
    const graph = expanded.locator('.local-monitor-sparkline');
    await expect(graph).toBeVisible();
    await expect(expanded.locator('.local-monitor-status')).toHaveText('Generating');
    const contrast = await expanded.evaluate(async panel => {
      const canvas = document.createElement('canvas');
      canvas.width = canvas.height = 1;
      const context = canvas.getContext('2d')!;
      function color(value: string) {
        context.clearRect(0, 0, 1, 1);
        context.fillStyle = value;
        context.fillRect(0, 0, 1, 1);
        return Array.from(context.getImageData(0, 0, 1, 1).data).map(channel => channel / 255);
      }
      const over = ([r, g, b, a]: number[], background: number[]) => [r, g, b].map((channel, index) => channel * a + background[index] * (1 - a));
      function backdrop(element: Element | null): number[] {
        if (!element) return [1, 1, 1];
        return over(color(getComputedStyle(element).backgroundColor), backdrop(element.parentElement));
      }
      const light = (rgb: number[]) => rgb.map(value => value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4)
        .reduce((sum, value, index) => sum + value * [0.2126, 0.7152, 0.0722][index], 0);
      const ratio = (foreground: number[], background: number[]) => {
        const values = [light(foreground), light(background)];
        return (Math.max(...values) + 0.05) / (Math.min(...values) + 0.05);
      };
      const line = panel.querySelector('.local-monitor-sparkline-line')!;
      const graphBackground = backdrop(line.parentElement);
      const fill = panel.querySelector('.local-monitor-meter-fill')!;
      const meterBackground = backdrop(fill.parentElement);
      const meterColor = color(getComputedStyle(fill).backgroundColor);
      meterColor[3] *= Number(getComputedStyle(fill).opacity);
      const generating = panel.querySelector('.local-monitor-status .local-monitor-dot')!;
      const pulse = generating.getAnimations().find(animation => (animation as CSSAnimation).animationName === 'local-monitor-pulse');
      if (!pulse?.effect) throw new Error('The Generating dot has no running pulse animation.');
      await pulse.ready;
      pulse.pause();
      pulse.currentTime = Number(pulse.effect.getComputedTiming().duration) / 2;
      const dotBackground = backdrop(generating.parentElement);
      const dotColor = color(getComputedStyle(generating).backgroundColor);
      dotColor[3] *= Number(getComputedStyle(generating).opacity);
      return {
        sparkline: ratio(over(color(getComputedStyle(line).stroke), graphBackground), graphBackground),
        meter: ratio(over(meterColor, meterBackground), meterBackground),
        generating: ratio(over(dotColor, dotBackground), dotBackground),
        pulseOpacity: Number(getComputedStyle(generating).opacity),
      };
    });
    expect(contrast.sparkline).toBeGreaterThanOrEqual(3);
    expect(contrast.meter).toBeGreaterThanOrEqual(3);
    expect(contrast.pulseOpacity).toBeLessThan(1);
    expect(contrast.generating).toBeGreaterThanOrEqual(3);
  });

  test('uses CanvasText for the Generating dot in forced colors', async ({ page }) => {
    await page.emulateMedia({ forcedColors: 'active', reducedMotion: 'reduce' });
    await page.goto('/local-monitor.html');
    expect(await page.evaluate(() => matchMedia('(forced-colors: active)').matches)).toBe(true);
    await page.getByRole('button', { name: 'Expand monitor' }).click();
    const dot = page.locator('.local-monitor-status .local-monitor-dot.is-generating');
    await expect(dot).toBeVisible();
    const colors = await dot.evaluate(element => {
      const probe = document.createElement('span');
      probe.style.color = 'CanvasText';
      document.body.append(probe);
      const expected = getComputedStyle(probe).color;
      probe.remove();
      return { actual: getComputedStyle(element).backgroundColor, expected };
    });
    expect(colors.actual).toBe(colors.expected);
  });

  test('wraps both rack suffixes beside Unload and in host chips at 364 pixels', async ({ page }) => {
    await page.setViewportSize({ width: 364, height: 760 });
    await page.goto('/local-monitor.html');
    await page.getByRole('button', { name: 'Expand monitor' }).click();
    const expanded = page.getByRole('dialog', { name: 'Pinned Local Models monitor' });
    const snapshot = await previewSnapshot(page);
    const ollama = snapshot.hosts.find(host => host.id === 'local-ollama')!;
    const loaded = snapshot.loadedModels.find(model => model.hostId === ollama.id)!;
    const racks = ['Rack A', 'Rack B'].map(suffix => ({
      id: `lan-${suffix.at(-1)}`, name: `Engineering GPU Cluster Inference Workstation · ${suffix}`, suffix,
    }));
    await pushMonitorSnapshot(page, {
      ...snapshot,
      hosts: racks.map(({ id, name }) => ({ ...ollama, id, name, builtin: false, scope: 'lan' })),
      loadedModels: racks.map(({ id, name }) => ({ ...loaded, hostId: id, hostName: name })),
    });
    for (const { id, name, suffix } of racks) {
      const residents = expanded.getByRole('region', { name: 'Loaded models' });
      const unload = page.getByRole('button', { name: `Unload ${loaded.name} from ${name}`, exact: true });
      await unload.scrollIntoViewIfNeeded();
      await expect(unload).toBeInViewport({ ratio: 1 });
      const row = residents.getByRole('listitem').filter({ has: unload });
      const label = row.getByText(`Ollama · ${name}`, { exact: true });
      const chip = expanded.locator(`.local-monitor-chip[data-id="${id}"] .local-monitor-host-name`);
      for (const hostLabel of [label, chip]) {
        await hostLabel.scrollIntoViewIfNeeded();
        await expect(hostLabel).toBeInViewport({ ratio: 1 });
        const layout = await hostLabel.evaluate((element, ending) => {
          const node = element.firstChild!;
          const text = node.textContent!;
          const range = document.createRange();
          range.setStart(node, text.lastIndexOf(ending));
          range.setEnd(node, text.length);
          const bounds = element.getBoundingClientRect();
          const suffixRects = Array.from(range.getClientRects());
          const full = document.createRange();
          full.selectNodeContents(element);
          return {
            lines: full.getClientRects().length,
            suffixVisible: suffixRects.length > 0 && suffixRects.every(rect => rect.width > 0
              && rect.left >= Math.max(0, bounds.left) - 0.5 && rect.right <= Math.min(innerWidth, bounds.right) + 0.5
              && rect.top >= bounds.top - 0.5 && rect.bottom <= Math.min(innerHeight, bounds.bottom) + 0.5),
          };
        }, suffix);
        expect(layout.suffixVisible, suffix).toBe(true);
        if (hostLabel === label) expect(layout.lines).toBeGreaterThan(1);
      }
    }
  });

  test('uses translucent monitor glass in both themes and solid fills for accessibility preferences', async ({ page, browserName }) => {
    await page.addInitScript(() => localStorage.setItem('pandacode.theme', 'dark'));
    await page.goto('/local-monitor.html');
    await page.getByRole('button', { name: 'Expand monitor' }).click();
    const expanded = page.getByRole('dialog', { name: 'Pinned Local Models monitor' });
    const glass = () => expanded.evaluate(element => {
      const style = getComputedStyle(element);
      const canvas = document.createElement('canvas');
      canvas.width = canvas.height = 1;
      const context = canvas.getContext('2d')!;
      context.fillStyle = style.backgroundColor;
      context.fillRect(0, 0, 1, 1);
      return {
        backdrop: style.backdropFilter,
        prefixedBackdrop: style.getPropertyValue('-webkit-backdrop-filter'),
        alpha: context.getImageData(0, 0, 1, 1).data[3] / 255,
      };
    });
    const themes = ['dark', 'light'];
    const setTheme = async (theme: string) => {
      await page.evaluate(value => {
        localStorage.setItem('pandacode.theme', value);
        dispatchEvent(new StorageEvent('storage', { key: 'pandacode.theme' }));
      }, theme);
      await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    };
    // Chromium computes the standard property only.
    const solid = { backdrop: 'none', prefixedBackdrop: browserName === 'webkit' ? 'none' : '', alpha: 1 };
    for (const theme of themes) {
      await setTheme(theme);
      const normal = await glass();
      expect(normal.backdrop).toBe('blur(28px) saturate(1.5)');
      if (browserName === 'webkit') expect(normal.prefixedBackdrop).toBe(normal.backdrop);
      expect(normal.alpha).toBeGreaterThan(0);
      expect(normal.alpha).toBeLessThan(1);

      await page.emulateMedia({ contrast: 'more' });
      expect(await page.evaluate(() => matchMedia('(prefers-contrast: more)').matches)).toBe(true);
      await expect.poll(glass).toEqual(solid);
      await page.emulateMedia({ contrast: 'no-preference' });
      await expect.poll(glass).toEqual(normal);
    }

    if (browserName === 'chromium') {
      const cdp = await page.context().newCDPSession(page);
      await cdp.send('Emulation.setEmulatedMedia', {
        features: [{ name: 'prefers-reduced-transparency', value: 'reduce' }],
      });
      expect(await page.evaluate(() => matchMedia('(prefers-reduced-transparency: reduce)').matches)).toBe(true);
    } else {
      // Playwright cannot emulate reduced transparency in WebKit. Activate the production CSS rule directly.
      const activated = await page.evaluate(() => {
        for (const sheet of document.styleSheets) {
          for (const rule of sheet.cssRules) {
            if (rule instanceof CSSMediaRule && rule.conditionText === '(prefers-reduced-transparency: reduce)'
              && rule.cssText.includes('.local-monitor-surface')) {
              rule.media.mediaText = 'all';
              return true;
            }
          }
        }
        return false;
      });
      expect(activated).toBe(true);
    }
    for (const theme of themes) {
      await setTheme(theme);
      await expect.poll(glass).toEqual(solid);
    }
  });

  test('standalone monitor receives live snapshots, shows memory pressure, unloads, and follows the theme', async ({ page, context }) => {
    await page.goto('/local-monitor.html');
    const html = page.locator('html');
    await expect(html).toHaveAttribute('data-theme', 'dark');
    const compact = page.getByRole('region', { name: 'Pinned Local Models monitor' });
    const expanded = page.getByRole('dialog', { name: 'Pinned Local Models monitor' });
    await expect(compact).toContainText('68.4 tok/s est.');
    await expect(expanded).toBeHidden();

    const windowState = await previewSnapshot(page);
    const push = (snapshot: LocalMonitorSnapshot) => pushMonitorSnapshot(page, snapshot);

    const snapshot = {
      ...windowState,
      updatedAtMs: Date.now(),
      hardware: { ...windowState.hardware, usedRamBytes: 60 * 1024 ** 3, memoryPressure: 'critical' as const },
      telemetry: { ...windowState.telemetry, tokensPerSec: 36.5, tokensPerSecEstimated: false, tpsHistory: [18, 29, 36.5] },
    };
    await push(snapshot);
    await expect(compact).toContainText('36.5 tok/s');
    await expect(compact.getByRole('meter', { name: 'Unified memory' })).toHaveAttribute('aria-valuenow', '94');
    await compact.getByRole('button', { name: 'Expand monitor' }).click();
    await expect(expanded).toBeVisible();
    await expect(expanded.getByRole('button', { name: 'Collapse monitor' })).toBeFocused();
    // The expand command emits a new preview snapshot, so push the measurements again in expanded mode.
    const expandedPrefs = await previewSnapshot(page);
    const expandedSnapshot = { ...snapshot, preferences: expandedPrefs.preferences, preferencesRevision: expandedPrefs.preferencesRevision };
    await push(expandedSnapshot);
    const rate = expanded.locator('.local-monitor-speed strong');
    await expect(rate).toHaveText('36.5');
    const line = expanded.locator('.local-monitor-sparkline-line');
    await expect(line).toHaveAttribute('d', /^M.* L/);
    const earlierPath = await line.getAttribute('d');
    await push({
      ...expandedSnapshot, updatedAtMs: snapshot.updatedAtMs + 1,
      telemetry: { ...snapshot.telemetry, tokensPerSec: 42, tpsHistory: [18, 29, 36.5, 42] },
    });
    await expect(rate).toHaveText('42.0');
    await expect(line).not.toHaveAttribute('d', earlierPath!);
    const memory = expanded.getByRole('region', { name: 'Memory and hardware' });
    await expect(memory.getByText('High', { exact: true })).toBeVisible();
    await expect(memory.getByRole('meter', { name: 'Unified memory' })).toHaveAttribute('aria-valuetext', '60.0 / 64.0 GB');

    const workspace = await context.newPage();
    await workspace.goto('/');
    await workspace.evaluate(() => localStorage.setItem('pandacode.theme', 'light'));
    await expect(html).toHaveAttribute('data-theme', 'light');
    await expect(page.locator('meta[name="theme-color"]')).toHaveAttribute('content', '#ffffff');
    await workspace.evaluate(() => localStorage.setItem('pandacode.theme', 'dark'));
    await expect(html).toHaveAttribute('data-theme', 'dark');
    await expect(page.locator('meta[name="theme-color"]')).toHaveAttribute('content', '#151515');
    await workspace.close();

    const loaded = expanded.getByRole('region', { name: 'Loaded models' });
    await expect(loaded.getByRole('listitem')).toHaveCount(2);
    await loaded.getByRole('button', { name: 'Unload Qwen3-Coder 30B A3B from Local MLX' }).click();
    await expect(loaded.getByRole('listitem')).toHaveCount(1);
    await expect(loaded).toContainText('Qwen2.5-Coder 7B');
    await page.keyboard.press('Escape');
    await expect(expanded).toBeHidden();
    await expect(compact.getByRole('button', { name: 'Expand monitor' })).toBeFocused();
  });
});
