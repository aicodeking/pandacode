import { expect, test, type Page } from '@playwright/test';
import { pauseClock } from './page-clock-helper';

const sidebar = (page: Page) => page.getByRole('region', { name: 'Bots', exact: true });
const botsBar = (page: Page) => page.locator('.sidebar-bots-bar');
const settingsDialog = (page: Page, name = 'Scout') => page.getByRole('dialog', { name: `${name} settings` });

interface BotClockProbe {
  active: number;
  fires: number;
  targets: number[];
  delays: number[];
  botsChanged: number;
  botCalls: number;
}

async function installClockAndProbe(page: Page): Promise<void> {
  await page.clock.install({ time: new Date('2026-12-03T11:59:00.000Z') });
  await page.addInitScript(() => {
    const w = window as any;
    const active = new Set<number>();
    w.__botClock = {
      activeCount: () => active.size,
      fires: 0,
      targets: [] as number[],
      delays: [] as number[],
      botsChanged: 0,
      botCalls: 0,
    };
    const origSetTimeout = window.setTimeout.bind(window);
    const origClearTimeout = window.clearTimeout.bind(window);
    const origSetInterval = window.setInterval.bind(window);
    const origClearInterval = window.clearInterval.bind(window);
    const fromBotsView = () => {
      const caller = (new Error().stack ?? '').match(/\/src\/[^:?\s)]+/)?.[0] ?? '';
      return /^\/src\/bots(?:-panels)?\.ts$/.test(caller);
    };
    window.setTimeout = ((handler: TimerHandler, timeout?: number, ...args: any[]) => {
      if (!fromBotsView()) return origSetTimeout(handler, timeout, ...args);
      const delay = Number(timeout ?? 0);
      w.__botClock.delays.push(delay);
      w.__botClock.targets.push(Date.now() + delay);
      const id = origSetTimeout((...cbArgs: any[]) => {
        active.delete(id);
        w.__botClock.fires += 1;
        if (typeof handler === 'function') handler(...cbArgs);
      }, timeout, ...args);
      active.add(id);
      return id;
    }) as typeof window.setTimeout;
    window.clearTimeout = ((id?: number) => {
      if (id !== undefined) active.delete(id);
      return origClearTimeout(id);
    }) as typeof window.clearTimeout;
    window.setInterval = ((handler: TimerHandler, timeout?: number, ...args: any[]) => {
      if (!fromBotsView()) return origSetInterval(handler, timeout, ...args);
      const id = origSetInterval((...cbArgs: any[]) => {
        w.__botClock.fires += 1;
        if (typeof handler === 'function') handler(...cbArgs);
      }, timeout, ...args);
      active.add(id);
      return id;
    }) as typeof window.setInterval;
    window.clearInterval = ((id?: number) => {
      if (id !== undefined) active.delete(id);
      return origClearInterval(id);
    }) as typeof window.clearInterval;
  });
}

async function openBotsAndPauseClock(page: Page): Promise<void> {
  await page.goto('/');
  await expect(botsBar(page)).toBeVisible();
  if (await botsBar(page).getAttribute('aria-pressed') !== 'true') await botsBar(page).click();
  await expect(sidebar(page)).toBeVisible();
  // Bot settings waits for provider discovery, which starts on a post-paint timer.
  await expect.poll(() => page.evaluate(() => localStorage.getItem('pandacode.providerCatalog'))).not.toBeNull();
  await pauseClock(page, Date.parse('2026-12-03T12:00:15.000Z'));
}

async function seedBotAndOpenSchedules(page: Page): Promise<void> {
  await openBotsAndPauseClock(page);
  await page.evaluate(async () => {
    const bridgePath = '/src/bridge.ts';
    const bridge = await import(bridgePath);
    const bot = (await bridge.call('bot_create', {
      input: {
        name: 'Scout',
        role: 'Monitor',
        instructions: 'Watch things.',
        goals: 'Keep watch.',
        avatar: 'panda:0',
        provider: 'claude',
        model: 'default',
        mode: 'ask',
        heartbeatMinutes: 30,
      },
    })) as { id: string };
    await bridge.call('bot_schedule_create', {
      botId: bot.id,
      input: {
        title: 'Digest',
        prompt: 'Check status',
        kind: 'interval',
        intervalMinutes: 10,
        timeOfDay: null,
        runAt: null,
      },
    });
    await bridge.subscribe('bots-changed', () => {
      (window as any).__botClock.botsChanged += 1;
    });
    const previewUrl = (window as any).__pandacodePreviewUrl;
    if (previewUrl) {
      const preview = await import(previewUrl);
      const origInvoke = preview.invoke;
      preview.invoke = async (command: string, args: Record<string, unknown>) => {
        if (command === 'bots_list' || command === 'bot_detail') {
          (window as any).__botClock.botCalls += 1;
        }
        return origInvoke(command, args);
      };
    }
  });
  await sidebar(page).getByRole('button', { name: 'Scout settings' }).click();
  const dialog = settingsDialog(page);
  await expect(dialog).toBeVisible();
  await dialog.getByRole('tab', { name: /^Schedules/ }).click();
  await expect(dialog.locator('.bp-meta')).toContainText('check-in in 30 min.');
  await expect(dialog.locator('.bots-items li', { hasText: 'Digest' })).toContainText('Every 10 minutes · next in 10 min.');
}

async function readProbe(page: Page): Promise<BotClockProbe> {
  return page.evaluate(() => {
    const c = (window as any).__botClock;
    return {
      active: c.activeCount(),
      fires: c.fires,
      targets: [...c.targets],
      delays: [...c.delays],
      botsChanged: c.botsChanged,
      botCalls: c.botCalls,
    };
  });
}

async function setDocumentHidden(page: Page, hidden: boolean): Promise<void> {
  await page.evaluate(isHidden => {
    Object.defineProperty(document, 'hidden', { configurable: true, get: () => isHidden });
    Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => (isHidden ? 'hidden' : 'visible') });
    document.dispatchEvent(new Event('visibilitychange'));
  }, hidden);
}

test.describe('bots relative-time refresh', () => {
  test('advances relative-time labels while open without bots-changed events or IPC polling', async ({ page }) => {
    await installClockAndProbe(page);
    await seedBotAndOpenSchedules(page);

    const dialog = settingsDialog(page);
    const meta = dialog.locator('.bp-meta');
    const scheduleRow = dialog.locator('.bots-items li', { hasText: 'Digest' });

    await page.evaluate(() => {
      (window as any).__headerTimeNode = document.querySelector('.bp-meta time[data-bot-age]');
      (window as any).__scheduleTimeNode = document.querySelector('.bots-items time[data-bot-age]');
    });

    const baseline = await readProbe(page);
    expect(baseline.active).toBe(1);
    // Every scheduled target lands on a :00 or :30 boundary, hitting exact minute boundaries.
    expect(baseline.targets[0] % 30_000).toBe(0);
    expect(baseline.delays[0]).toBeGreaterThan(0);
    expect(baseline.delays[0]).toBeLessThanOrEqual(30_000);

    // Advance 45 s past the 12:01:00 minute boundary: 29m15s -> 29 min., 9m15s -> 9 min.
    await page.clock.runFor(45_000);
    await expect(meta).toContainText('check-in in 29 min.');
    await expect(scheduleRow).toContainText('Every 10 minutes · next in 9 min.');

    // Advance 4 more minutes past 12:05:00.
    await page.clock.runFor(4 * 60_000);
    await expect(meta).toContainText('check-in in 25 min.');
    await expect(scheduleRow).toContainText('Every 10 minutes · next in 5 min.');

    const after = await readProbe(page);
    expect(after.active).toBe(1);
    expect(after.targets.every(target => target % 30_000 === 0)).toBe(true);
    expect(after.targets.some(target => target % 60_000 === 0)).toBe(true);
    expect(after.botsChanged).toBe(baseline.botsChanged);
    expect(after.botCalls).toBe(baseline.botCalls);

    // Text updates in place rather than re-rendering the panel.
    const sameNodes = await page.evaluate(() => (
      document.querySelector('.bp-meta time[data-bot-age]') === (window as any).__headerTimeNode
      && document.querySelector('.bots-items time[data-bot-age]') === (window as any).__scheduleTimeNode
    ));
    expect(sameNodes).toBe(true);
  });

  test('clears the timer when the Bots view closes and fires nothing afterwards', async ({ page }) => {
    await installClockAndProbe(page);
    await seedBotAndOpenSchedules(page);

    const dialog = settingsDialog(page);
    expect((await readProbe(page)).active).toBe(1);

    await page.keyboard.press('Escape');
    await expect(dialog).toBeHidden();

    const closed = await readProbe(page);
    expect(closed.active).toBe(0);

    await page.clock.runFor(10 * 60_000);
    const afterTenMinutes = await readProbe(page);
    expect(afterTenMinutes.active).toBe(0);
    expect(afterTenMinutes.fires).toBe(closed.fires);

    // Visibility transitions after unmount must not revive the timer either.
    await setDocumentHidden(page, true);
    await setDocumentHidden(page, false);
    await page.clock.runFor(2 * 60_000);
    const afterVisibility = await readProbe(page);
    expect(afterVisibility.active).toBe(0);
    expect(afterVisibility.fires).toBe(closed.fires);
  });

  test('pauses while document.hidden and catches up when visible again', async ({ page }) => {
    await installClockAndProbe(page);
    await seedBotAndOpenSchedules(page);

    const dialog = settingsDialog(page);
    const meta = dialog.locator('.bp-meta');
    const scheduleRow = dialog.locator('.bots-items li', { hasText: 'Digest' });

    await setDocumentHidden(page, true);
    const hiddenStart = await readProbe(page);
    expect(hiddenStart.active).toBe(0);

    await page.clock.runFor(5 * 60_000);
    const stillHidden = await readProbe(page);
    expect(stillHidden.active).toBe(0);
    expect(stillHidden.fires).toBe(hiddenStart.fires);
    await expect(meta).toContainText('check-in in 30 min.');
    await expect(scheduleRow).toContainText('Every 10 minutes · next in 10 min.');

    // Becoming visible updates stale labels immediately and restarts the single timer.
    await setDocumentHidden(page, false);
    await expect(meta).toContainText('check-in in 25 min.');
    await expect(scheduleRow).toContainText('Every 10 minutes · next in 5 min.');
    const resumed = await readProbe(page);
    expect(resumed.active).toBe(1);

    await page.clock.runFor(2 * 60_000);
    await expect(meta).toContainText('check-in in 23 min.');
    await expect(scheduleRow).toContainText('Every 10 minutes · next in 3 min.');
  });

  test('runs no age timer when no [data-bot-age] elements exist and scopes aria-live to status elements', async ({ page }) => {
    await installClockAndProbe(page);
    await openBotsAndPauseClock(page);

    await page.evaluate(async () => {
      const bridgePath = '/src/bridge.ts';
      const bridge = await import(bridgePath);
      await bridge.call('bot_create', {
        input: {
          name: 'QuietBot',
          role: 'Helper',
          instructions: 'Stand by.',
          goals: '',
          avatar: 'panda:0',
          provider: 'claude',
          model: 'default',
          mode: 'ask',
          heartbeatMinutes: 0,
        },
      });
    });

    await sidebar(page).getByRole('button', { name: 'QuietBot settings' }).click();
    const dialog = settingsDialog(page, 'QuietBot');
    await expect(dialog).toBeVisible();

    // Profile with heartbeatMinutes: 0 has zero [data-bot-age] nodes -> no timer is scheduled.
    await expect(dialog.locator('[data-bot-age]')).toHaveCount(0);
    const onProfile = await readProbe(page);
    expect(onProfile.active).toBe(0);
    expect(onProfile.delays).toEqual([]);

    // aria-live="polite" is NOT on the whole .bots-detail section; specific status elements carry status semantics.
    await expect(dialog.locator('.bots-detail')).not.toHaveAttribute('aria-live');
    await expect(dialog.locator('.bs-saved')).toHaveAttribute('role', 'status');
    await expect(dialog.locator('.bs-saved')).toHaveAttribute('aria-live', 'polite');
    await expect(dialog.locator('.bp-state')).toHaveAttribute('role', 'status');
    await expect(dialog.locator('.bp-state')).toHaveAttribute('aria-live', 'polite');

    // Pausing reveals .bots-banner with polite status semantics, still with no [data-bot-age] timer.
    await dialog.getByRole('button', { name: 'Pause' }).click();
    await expect(dialog.locator('.bots-banner')).toHaveAttribute('role', 'status');
    await expect(dialog.locator('.bots-banner')).toHaveAttribute('aria-live', 'polite');
    expect((await readProbe(page)).active).toBe(0);
    await dialog.getByRole('button', { name: 'Resume' }).click();
    await expect(dialog.locator('.bots-banner')).toHaveCount(0);

    // Empty Schedules tab also has zero [data-bot-age] nodes -> still no timer or ticks.
    await dialog.getByRole('tab', { name: /^Schedules/ }).click();
    await expect(dialog.locator('[data-bot-age]')).toHaveCount(0);
    await page.clock.runFor(5 * 60_000);
    const onEmptySchedules = await readProbe(page);
    expect(onEmptySchedules.active).toBe(0);
    expect(onEmptySchedules.fires).toBe(0);

    // Adding a memory introduces a [data-bot-age] node -> timer starts; returning to Profile (no ages) stops it.
    await dialog.getByRole('tab', { name: /^Memory/ }).click();
    await dialog.getByRole('textbox', { name: 'New memory' }).fill('Prefers concise diffs');
    await dialog.getByRole('button', { name: 'Remember' }).click();
    await expect(dialog.locator('[data-bot-age]')).toHaveCount(1);
    expect((await readProbe(page)).active).toBe(1);

    await dialog.getByRole('tab', { name: /^Profile/ }).click();
    await expect(dialog.locator('[data-bot-age]')).toHaveCount(0);
    expect((await readProbe(page)).active).toBe(0);
  });

  test('ageHtml treats <= 0, non-finite and out-of-range timestamps as empty markup, never epoch 0', async ({ page }) => {
    await page.goto('/');
    const results = await page.evaluate(async () => {
      const panelsPath = '/src/bots-panels.ts';
      const { age, ageHtml } = await import(panelsPath);
      const now = Date.parse('2026-12-03T12:00:00.000Z');
      const invalid = [0, -0, -1, -60_000, 0.5, Number.NaN, Number.POSITIVE_INFINITY, Number.NEGATIVE_INFINITY, 8_640_000_000_000_001, -8_640_000_000_000_001, 1e20];
      return {
        invalidHtml: invalid.map(value => ageHtml(value, now)),
        invalidAge: invalid.map(value => age(value, now)),
        validHtml: ageHtml(now - 5 * 60_000, now),
        maxValidHtml: ageHtml(8_640_000_000_000_000, now),
      };
    });
    for (const html of results.invalidHtml) {
      expect(html).toBe('');
      expect(html).not.toContain('1970-01-01');
    }
    for (const label of results.invalidAge) expect(label).toBe('');
    expect(results.validHtml).toContain('datetime="2026-12-03T11:55:00.000Z"');
    expect(results.maxValidHtml).toContain('datetime="+275760-09-13T00:00:00.000Z"');
  });
});
