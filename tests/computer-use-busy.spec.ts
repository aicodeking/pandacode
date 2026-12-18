import { expect, test } from '@playwright/test';
import type { Locator } from '@playwright/test';
import { BUSY_GRACE_MS, prompt, settings, calls, approval, openComputerApp, openComputerSettings, handoff, computerUiReady } from './computer-use-helpers';

/** The chip's visible text (or an attribute) without the FSI/PDI isolates around names. */
const shown = (locator: Locator, attribute?: string) => expect.poll(() => locator.evaluate((el, attribute) =>
  (attribute ? el.getAttribute(attribute) : el.textContent)?.replace(/[\u2068\u2069]/g, '') ?? null, attribute));

test('stopping computer actions closes open prompts and says so in a toast', async ({ page }) => {
  await openComputerApp(page);
  const events = await page.evaluate(async () => {
    const { subscribe } = await import('/src/bridge.ts');
    const log: string[] = [];
    const stops = await Promise.all(['computer-stopped', 'computer-changed', 'computer-approval-done', 'computer-handoff-done'].map(name => subscribe(name, () => log.push(name))));
    (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes' });
    (window as any).__previewComputerHandoff({});
    (window as any).__previewComputerStop();
    stops.forEach(stop => stop());
    return log;
  });
  expect(events).toEqual(['computer-stopped', 'computer-changed', 'computer-approval-done', 'computer-handoff-done']);
  await expect(page.locator('#toast')).toContainText('Stopped computer actions. Always-allowed apps will ask again.');
  await expect(approval(page)).toHaveCount(0);
  await expect(handoff(page)).toHaveCount(0);
});

test('a busy chip names the agent and app while a batch runs, and Stop stops it', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await expect(chip).toBeHidden();
  const busy = (event: Record<string, unknown>) => page.evaluate(e => (window as any).__previewComputerBusy(e), event);
  await busy({ app: 'Safari', agent: 'Codex', busy: true });
  await expect(chip).toBeVisible();
  await shown(chip.locator('.computer-busy-text')).toBe('Codex is using Safari');
  await expect(page.locator('.computer-busy-live')).toHaveText('Codex is using Safari');
  await busy({ app: 'Notes', agent: 'Claude Code', busy: true });
  await shown(chip.locator('.computer-busy-text')).toBe('Codex is using Safari and 1 more app');
  // The app tooltip (not a native multi-line title) and the description name the other app.
  await expect(chip.getByRole('button', { name: /^Stop:/ })).toHaveAttribute('data-tip', /Also: Claude Code is using Notes\./);
  await expect(chip.getByRole('button', { name: /^Stop:/ })).not.toHaveAttribute('title', /./);
  await expect(chip.getByRole('button', { name: /^Stop:/ })).toHaveAccessibleDescription(/^Stops every agent’s computer actions now\. Apps you set to Always allow will ask again until you turn computer use off and on, or restart PandaCode\..*Also: Claude Code is using Notes\.$/);
  await busy({ app: 'Safari', agent: 'Codex', busy: false });
  await shown(chip.locator('.computer-busy-text')).toBe('Claude Code is using Notes');
  await busy({ app: 'Notes', agent: 'Claude Code', busy: false });
  // Stays up through the grace period after the last batch, then hides.
  await expect(chip).toBeVisible();
  await expect(chip).toBeHidden({ timeout: 4000 });

  await busy({ app: 'Safari', agent: 'Codex', busy: true });
  await page.evaluate(() => { (window as any).__computerCalls = []; });
  await chip.getByRole('button', { name: 'Stop: Codex is using Safari' }).click();
  await expect.poll(() => calls(page, 'computer_stop')).toEqual([{}]);
  await expect(page.locator('#toast')).toContainText('Stopped computer actions. Always-allowed apps will ask again.');
  await expect(chip).toBeHidden();
});

test('back-to-back batches keep the busy chip up and announce it once', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  const seen = await page.evaluate(async () => {
    const live = document.querySelector('.computer-busy-live')!;
    const announced: string[] = [], shown: boolean[] = [];
    new MutationObserver(() => { if (live.textContent) announced.push(live.textContent); }).observe(live, { childList: true, characterData: true, subtree: true });
    const chipEl = document.querySelector<HTMLElement>('.computer-busy')!;
    const fire = (busy: boolean) => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy });
    const wait = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));
    fire(true); await wait(50); shown.push(!chipEl.hidden);
    fire(false); await wait(100); shown.push(!chipEl.hidden);
    fire(true); await wait(50); shown.push(!chipEl.hidden);
    return { announced, shown };
  });
  expect(seen).toEqual({ announced: ['Codex is using Safari'], shown: [true, true, true] });
  await expect(chip).toBeVisible();
  // computer-stopped hides it at once, without the grace period.
  await page.evaluate(() => (window as any).__previewComputerStop());
  await expect(chip).toBeHidden({ timeout: 500 });
});

test('Stop stays usable in the grace period after the last batch; only Take over disables', async ({ page }) => {
  await openComputerApp(page);
  const busy = (event: Record<string, unknown>) => page.evaluate(e => (window as any).__previewComputerBusy(e), event);
  await busy({ app: 'Safari', agent: 'Codex', busy: true });
  const stop = page.getByRole('button', { name: /^Stop:/ });
  const takeOver = page.getByRole('button', { name: /^Take over:/ });
  await expect(stop).toBeEnabled();
  await stop.focus();
  await busy({ app: 'Safari', agent: 'Codex', busy: false });
  await expect(page.locator('.computer-busy')).toBeVisible();
  await expect(takeOver).toBeDisabled();
  await expect(stop).toBeEnabled();
  // Focus stays on the chip when a batch ends.
  await expect(stop).toBeFocused();
  // A new batch in the grace period enables Take over again.
  await busy({ app: 'Safari', agent: 'Codex', busy: true });
  await expect(takeOver).toBeEnabled();
  // Stop between batches still stops (native's Stop works with nothing running).
  await busy({ app: 'Safari', agent: 'Codex', busy: false });
  await page.evaluate(() => { (window as any).__computerCalls = []; });
  await stop.click();
  await expect.poll(() => calls(page, 'computer_stop')).toEqual([{}]);
  await expect(page.locator('.computer-busy')).toBeHidden();
});

test('a batch that ends while computer_status is in flight does not stick the busy chip', async ({ page }) => {
  // Native read Safari as running, then the batch ended before the reply arrived.
  await page.addInitScript(() => {
    (window as any).__previewComputerBusySeed = [{ app: 'Safari', agent: 'Codex' }];
    (window as any).__computerDelay = { computer_status: 1500 };
  });
  await page.goto('/');
  await page.waitForFunction(() => (window as any).__computerCalls?.some((c: { command: string }) => c.command === 'computer_status'));
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: false }));
  // Past the delayed reply: the replayed busy:false wins over the stale list.
  await page.waitForTimeout(2500);
  await expect(page.locator('.computer-busy')).toBeHidden();
});

test('a stop keeps each batch in computer_status until its own busy:false, like native', async ({ page }) => {
  await openComputerApp(page);
  const listed = () => page.evaluate(async () => (await (await import('/src/bridge.ts' as string)).call('computer_status', {})).busy);
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  await page.evaluate(() => (window as any).__previewComputerStop());
  await expect(page.locator('.computer-busy')).toBeHidden({ timeout: 500 });
  expect(await listed()).toEqual([{ app: 'Safari', agent: 'Codex', id: expect.any(Number) }]);
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: false }));
  expect(await listed()).toEqual([]);
  await expect(page.locator('.computer-busy')).toBeHidden();
});

test('after a reload the busy chip shows what computer_status reports running', async ({ page }) => {
  await page.addInitScript(() => { (window as any).__previewComputerBusySeed = [{ app: 'Safari', agent: 'Codex' }]; });
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await shown(chip.locator('.computer-busy-text')).toBe('Codex is using Safari');
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: false }));
  await expect(chip).toBeHidden({ timeout: 4000 });
});

test('in Settings the busy chip docks at the foot of the section list, over no Settings control', async ({ page }) => {
  await openComputerSettings(page);
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Notes', agent: 'Claude Code', busy: true }));
  const chip = page.locator('.computer-busy');
  await expect(chip).toBeVisible();
  await expect(chip.getByRole('button', { name: 'Stop: Codex is using Safari and 1 more app' })).toBeVisible();
  // The section list is narrow: a short form that fits, the full line stays in Stop's name.
  await shown(chip.locator('.computer-busy-text')).toBe('Using Safari +1');
  expect(await chip.locator('.computer-busy-text').evaluate(element => element.scrollWidth <= element.clientWidth)).toBe(true);
  await expect.poll(() => page.evaluate(() => {
    const box = document.querySelector('.computer-busy')!.getBoundingClientRect();
    const nav = document.querySelector('#settings-page .settings-nav')!.getBoundingClientRect();
    const inside = box.left >= nav.left && box.right <= nav.right && box.bottom <= nav.bottom;
    const controls = [...document.querySelectorAll('#settings-page :is(button, input, select, textarea, a[href], [role="tab"], [role="switch"])')]
      .map(element => element.getBoundingClientRect()).filter(rect => rect.width > 0 && rect.height > 0);
    const hit = controls.some(rect => rect.left < box.right && box.left < rect.right && rect.top < box.bottom && box.top < rect.bottom);
    return { inside, hit };
  })).toEqual({ inside: true, hit: false });
});

test('a failed computer_stop says so and leaves Stop enabled', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  await page.evaluate(() => { (window as any).__computerFail = 'computer_stop'; });
  const stop = chip.getByRole('button', { name: 'Stop: Codex is using Safari' });
  await stop.click();
  await expect(page.locator('#toast')).toContainText('Couldn’t stop computer actions: ');
  await expect(stop).toBeEnabled();
  await expect(chip).toBeVisible();
  // The chip docks bottom right like the toast: it moves above it, so the error stays readable.
  await expect.poll(() => page.evaluate(() => {
    const a = document.querySelector('.computer-busy')!.getBoundingClientRect(), b = document.querySelector('#toast')!.getBoundingClientRect();
    const hit = document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2);
    return (a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top) && !!hit?.closest('#toast');
  })).toBe(true);
});

test('the busy chip stays above a growing composer', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.locator('.computer-busy');
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  await expect(chip).toBeVisible();
  await page.locator('#composer-area').evaluate(element => { (element as HTMLElement).style.minHeight = `${element.getBoundingClientRect().height + 120}px`; });
  await expect.poll(async () => page.evaluate(() => {
    const chipBox = document.querySelector('.computer-busy')!.getBoundingClientRect();
    return chipBox.bottom <= document.querySelector('#composer-area')!.getBoundingClientRect().top;
  })).toBe(true);
});

test('in a narrow pane the busy chip stacks above the handoff panel', async ({ page }) => {
  await page.setViewportSize({ width: 760, height: 800 });
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: 'Sign in' }));
  await expect(handoff(page)).toBeVisible();
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  await expect(page.locator('.computer-busy')).toBeVisible();
  await expect.poll(async () => page.evaluate(() => {
    const a = document.querySelector('.computer-busy')!.getBoundingClientRect();
    const b = document.querySelector('dialog.computer-handoff')!.getBoundingClientRect();
    return a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top;
  })).toBe(true);
  // Stacked, it takes the short form (the full line is its tip) and lines its start edge up with the panel.
  const text = page.locator('.computer-busy .computer-busy-text');
  await shown(text).toBe('Using Safari');
  await shown(text, 'data-tip').toBe('Codex is using Safari');
  expect(await page.evaluate(() => Math.abs(document.querySelector('.computer-busy')!.getBoundingClientRect().left - document.querySelector('dialog.computer-handoff')!.getBoundingClientRect().left))).toBeLessThanOrEqual(1);
});

test('at 1100 px the busy chip raised above the handoff panel stays clear of the action dock', async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 800 });
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: 'Sign in' }));
  await expect(handoff(page)).toBeVisible();
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  await expect(page.locator('.computer-busy')).toBeVisible();
  await expect.poll(async () => page.evaluate(() => {
    const apart = (a: DOMRect, b: DOMRect) => a.right <= b.left || b.right <= a.left || a.bottom <= b.top || b.bottom <= a.top;
    const chip = document.querySelector('.computer-busy')!.getBoundingClientRect();
    return ['#action-dock', 'dialog.computer-handoff'].map(selector => apart(chip, document.querySelector(selector)!.getBoundingClientRect()));
  })).toEqual([true, true]);
});

test('a held app and a new batch in another app: the chip names both in full and Let agents back in names the held app', async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 800 });
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Notes', agent: 'Codex', busy: true }));
  await chip.getByRole('button', { name: /^Take over/ }).click();
  await shown(chip.locator('.computer-busy-text')).toBe('You have control of Notes');
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Claude Code', busy: true }));
  const text = chip.locator('.computer-busy-text');
  await shown(text).toBe('Claude Code is using Safari. You have control of Notes.');
  expect(await text.evaluate(node => node.scrollWidth <= node.clientWidth && node.scrollHeight <= node.clientHeight + 1)).toBe(true);
  const handBack = chip.getByRole('button', { name: 'Let agents back in to Notes' });
  await expect(handBack).toBeVisible();
  await expect(handBack).toHaveAttribute('data-tip', 'Lets agents use Notes again.');
  await expect(chip.getByRole('button', { name: /^Stop/ })).toBeVisible();
  await expect(chip.getByRole('button', { name: /^Take over/ })).toBeVisible();
  // Every button sits inside the chip, none over the text.
  expect(await chip.evaluate(node => {
    const box = node.getBoundingClientRect(), line = node.querySelector('.computer-busy-text')!.getBoundingClientRect();
    return [...node.querySelectorAll<HTMLElement>('button:not([hidden])')].every(button => {
      const b = button.getBoundingClientRect();
      return b.left >= box.left && b.right <= box.right && b.bottom <= box.bottom && (b.top >= line.bottom || b.left >= line.right);
    });
  })).toBe(true);
});

test('computer_stop mirrors the tray Stop: computer-stopped, computer-changed, then open prompts settle', async ({ page }) => {
  await openComputerApp(page);
  const events = await page.evaluate(async () => {
    const seen: string[] = [];
    const { subscribe } = await import('/src/bridge.ts' as string);
    for (const name of ['computer-stopped', 'computer-changed', 'computer-approval-done']) await subscribe(name, () => seen.push(name));
    (window as any).__previewComputerApproval({ app: 'Notes' });
    const { call } = await import('/src/bridge.ts' as string);
    await call('computer_stop', {});
    const status = await call('computer_status', {});
    return { seen, stoppedSince: status.stoppedSince };
  });
  expect(events).toEqual({ seen: ['computer-stopped', 'computer-changed', 'computer-approval-done'], stoppedSince: true });
});

test('the mock status starts with stoppedSince false', async ({ page }) => {
  await openComputerApp(page);
  expect(await page.evaluate(async () => (await (await import('/src/bridge.ts' as string)).call('computer_status', {})).stoppedSince)).toBe(false);
});

test('keyboard Stop on the busy chip returns focus to the composer', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  const stop = chip.getByRole('button', { name: 'Stop: Codex is using Safari' });
  await stop.focus();
  await page.keyboard.press('Enter');
  await expect(chip).toBeHidden();
  await expect(prompt(page)).toBeFocused();
});

test('focus on Stop moves to the composer when the chip disables or hides on its own', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  const busy = (value: boolean) => page.evaluate(v => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: v }), value);
  const stop = chip.getByRole('button', { name: 'Stop: Codex is using Safari' });
  // The last batch ends: the chip hides after the grace period.
  await busy(true);
  await stop.focus();
  await busy(false);
  await page.waitForTimeout(BUSY_GRACE_MS + 200);
  await expect(chip).toBeHidden();
  await expect(prompt(page)).toBeFocused();
  // computer-stopped hides it at once.
  await busy(true);
  await stop.focus();
  await page.evaluate(() => (window as any).__previewComputerStop());
  await expect(chip).toBeHidden();
  await expect(prompt(page)).toBeFocused();
});

test('the busy chip names two agents in one app as one app', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Claude Code', busy: true }));
  await shown(chip.locator('.computer-busy-text')).toBe('Codex and Claude Code are using Safari');
});

test('a batch listed in computer_status and replayed from its event counts once, by id', async ({ page }) => {
  // Native listed batch 7, and its busy:true event also landed while computer_status was in flight.
  await page.addInitScript(() => {
    (window as any).__previewComputerBusySeed = [{ app: 'Safari', agent: 'Codex', id: 7 }];
    (window as any).__computerDelay = { computer_status: 800 };
  });
  await page.goto('/');
  // The busy installer has subscribed and its computer_status read is in flight (other modules read the status too).
  await computerUiReady(page);
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true, id: 7 }));
  const chip = page.locator('.computer-busy');
  await shown(chip.locator('.computer-busy-text')).toBe('Codex is using Safari', { timeout: 5000 });
  await page.evaluate(() => (window as any).__previewComputerBusy({ busy: false, app: 'Safari', agent: 'Codex', id: 7 }));
  // One batch ended, nothing else runs: the chip goes after its grace period.
  await expect(chip).toBeHidden({ timeout: 4000 });
});

test('the busy mock sends an id on each edge and in computer_status, like native', async ({ page }) => {
  await openComputerApp(page);
  const seen = await page.evaluate(async () => {
    const { call, subscribe } = await import('/src/bridge.ts' as string);
    const events: unknown[] = [];
    await subscribe('computer-busy', (event: unknown) => events.push(event));
    const id = (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true });
    const listed = (await call('computer_status', {})).busy;
    (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: false });
    return { id, listed, events };
  });
  expect(seen.listed).toEqual([{ app: 'Safari', agent: 'Codex', id: seen.id }]);
  expect(seen.events).toEqual([{ app: 'Safari', agent: 'Codex', busy: true, id: seen.id }, { app: 'Safari', agent: 'Codex', busy: false, id: seen.id }]);
});

test('Take over ends the batches without pausing Always allow and holds the app until the user lets agents back in', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  const takeOver = chip.getByRole('button', { name: 'Take over: Codex is using Safari' });
  await expect(takeOver).toHaveAccessibleDescription(/^Ends the agents’ current actions/);
  await page.evaluate(() => { (window as any).__computerCalls = []; });
  await takeOver.focus();
  await page.keyboard.press('Enter');
  await expect.poll(() => calls(page, 'computer_take_over')).toEqual([{}]);
  expect(await calls(page, 'computer_stop')).toEqual([]);
  // The chip stays, saying the user has control, with Let agents back in alone; focus moves from Take over to it.
  await shown(chip.locator('.computer-busy-text')).toBe('You have control of Safari');
  const handBack = chip.getByRole('button', { name: 'Let agents back in to Safari' });
  await expect(handBack).toBeFocused();
  await expect(handBack).toHaveAccessibleDescription('Lets agents use Safari again.');
  await expect(handBack).toHaveAttribute('data-tip', 'Lets agents use Safari again.');
  await expect(chip.getByRole('button', { name: /^Stop/ })).toBeHidden();
  await expect(takeOver).toBeHidden();
  await expect(page.locator('.computer-busy-live')).toHaveText('You have control of Safari. Agents stay out until you let them back in.');
  await expect(page.locator('#toast')).not.toContainText('Stopped computer actions');
  // Not a stop: the next prompt is not marked as after a stop, and status reports no latch.
  const status = await page.evaluate(async () => (await (await import('/src/bridge.ts' as string)).call('computer_status', {})));
  expect(status.stoppedSince).toBe(false);
  // While held, a new batch for that app is refused (native refuses before the batch starts: no busy event).
  expect(await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }))).toBeUndefined();
  await shown(chip.locator('.computer-busy-text')).toBe('You have control of Safari');
  // Letting them back in works again: the chip goes, focus returns to the composer, and a batch runs again.
  await handBack.click();
  await expect.poll(() => calls(page, 'computer_hand_back')).toEqual([{}]);
  await expect(chip).toBeHidden();
  await expect(prompt(page)).toBeFocused();
  await expect(page.locator('.computer-busy-live')).toHaveText('Agents can use Safari again.');
  expect(await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }))).toEqual(expect.any(Number));
  await shown(chip.locator('.computer-busy-text')).toBe('Codex is using Safari');
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  await expect(approval(page)).toBeVisible();
  await expect(approval(page).locator('#computer-approval-paused')).toHaveCount(0);
});

test('a failed Take over says so and leaves the button usable', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  await page.evaluate(() => { (window as any).__computerFail = 'computer_take_over'; });
  const takeOver = chip.getByRole('button', { name: 'Take over: Codex is using Safari' });
  await takeOver.focus();
  await page.keyboard.press('Enter');
  await expect(page.locator('#toast')).toContainText('Couldn’t take over: Computer use isn’t responding.');
  await expect(takeOver).toBeEnabled();
  await expect(takeOver).toBeFocused();
  await expect(chip.getByRole('button', { name: /^Let agents back in/ })).toBeHidden();
  // Nothing is held: a new batch for the app still runs.
  expect(await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }))).toEqual(expect.any(Number));
});

test('a new batch right after a hand back is announced', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true, id: 1 }));
  await chip.getByRole('button', { name: /^Take over/ }).click();
  await chip.getByRole('button', { name: 'Let agents back in to Safari' }).click();
  await expect(chip).toBeHidden();
  // Well inside the grace period that otherwise keeps a quick return quiet.
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true, id: 2 }));
  await expect(chip).toBeVisible();
  await expect(page.locator('.computer-busy-live')).toHaveText('Codex is using Safari');
});

test('a stop and turning computer use off end the hold', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  const takeOverSafari = async () => {
    await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
    await chip.getByRole('button', { name: /^Take over/ }).click();
    await shown(chip.locator('.computer-busy-text')).toBe('You have control of Safari');
  };
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true }));
  await takeOverSafari();
  await page.evaluate(() => (window as any).__previewComputerStop());
  await expect(chip).toBeHidden();
  expect(await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }))).toEqual(expect.any(Number));
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: false }));
  await takeOverSafari();
  await page.evaluate(async () => (await import('/src/bridge.ts' as string)).call('computer_set_settings', { settings: { enabled: false } }));
  await expect(chip).toBeHidden();
  expect(await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }))).toEqual(expect.any(Number));
});

test('a Take over that holds nothing does not claim control', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  // The batch ends while the call is in flight: native holds nothing and answers [].
  await page.evaluate(() => { (window as any).__computerDelay = { computer_take_over: 300 }; });
  await chip.getByRole('button', { name: /^Take over/ }).click();
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: false }));
  await shown(chip.locator('.computer-busy-text')).toBe('Nothing to take over — the agent already finished');
  await expect(chip).not.toContainText('You have control');
  await expect(chip.getByRole('button', { name: /^Let agents back in/ })).toBeHidden();
  await expect(chip.getByRole('button', { name: /^Take over/ })).toBeHidden();
  await expect(chip).toBeHidden({ timeout: BUSY_GRACE_MS + 1000 });
  // Nothing is held: a new batch for the app runs.
  expect(await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }))).toEqual(expect.any(Number));
  await shown(chip.locator('.computer-busy-text')).toBe('Codex is using Safari');
});

test('Let agents back in survives a window reload while the user holds an app', async ({ page }) => {
  // Native keeps the hold across a webview reload and lists it in computer_status().held.
  await page.addInitScript(() => { (window as any).__previewComputerHeldSeed = ['Safari']; });
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await shown(chip.locator('.computer-busy-text')).toBe('You have control of Safari');
  const letBack = chip.getByRole('button', { name: 'Let agents back in to Safari' });
  await expect(letBack).toBeVisible();
  await expect(chip.getByRole('button', { name: /^Stop/ })).toBeHidden();
  expect(await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }))).toBeUndefined();
  await letBack.click();
  await expect.poll(() => calls(page, 'computer_hand_back')).toEqual([{}]);
  await expect(chip).toBeHidden();
  expect(await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }))).toEqual(expect.any(Number));
});

test('in Settings the held chip names the app without truncation', async ({ page }) => {
  await openComputerSettings(page);
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  const chip = page.getByRole('group', { name: 'Computer use' });
  // Take over is offered in Settings too.
  await chip.getByRole('button', { name: 'Take over: Codex is using Safari' }).click();
  const text = chip.locator('.computer-busy-text');
  await shown(text).toBe('Holding Safari');
  await shown(text, 'data-tip').toBe('You have control of Safari');
  expect(await text.evaluate(element => element.scrollWidth <= element.clientWidth)).toBe(true);
  await expect(chip.getByRole('button', { name: 'Let agents back in to Safari' })).toBeVisible();
  expect(await page.evaluate(() => {
    const box = document.querySelector('.computer-busy')!.getBoundingClientRect();
    const nav = document.querySelector('#settings-page .settings-nav')!.getBoundingClientRect();
    return box.left >= nav.left && box.right <= nav.right;
  })).toBe(true);
});

test('in Settings the busy chip offers Take over and Stop without truncating its buttons', async ({ page }) => {
  await openComputerSettings(page);
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  const chip = page.getByRole('group', { name: 'Computer use' });
  for (const name of ['Take over: Codex is using Safari', 'Stop: Codex is using Safari']) {
    const button = chip.getByRole('button', { name });
    await expect(button).toBeVisible();
    expect(await button.evaluate(element => element.scrollWidth <= element.clientWidth)).toBe(true);
  }
  await shown(chip.locator('.computer-busy-text'), 'data-tip').toBe('Codex is using Safari');
});

test('F6 moves focus to the busy chip and back', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  const chip = page.getByRole('group', { name: 'Computer use' });
  await prompt(page).focus();
  await page.keyboard.press('F6');
  await expect(chip.getByRole('button', { name: 'Take over: Codex is using Safari' })).toBeFocused();
  await page.keyboard.press('F6');
  await expect(prompt(page)).toBeFocused();
  // An open handoff panel owns F6: the chip stops advertising it until the panel closes.
  const id = await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: 'Sign in' }));
  await expect(chip.locator('button[aria-keyshortcuts]')).toHaveCount(0);
  await page.evaluate(handoffId => (window as any).__previewComputerHandoffDone(handoffId), id);
  await expect(chip.locator('button[aria-keyshortcuts="F6"]')).toHaveCount(3);
  // Hidden, the chip leaves F6 alone.
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: false }));
  await expect(chip).toBeHidden({ timeout: 4000 });
  await page.keyboard.press('F6');
  await expect(prompt(page)).toBeFocused();
});

test('a shared modal dims the busy chip and the handoff panel: both stack under its scrim', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await page.evaluate(e => (window as any).__previewComputerBusy(e), { app: 'Safari', agent: 'Codex', busy: true });
  await expect(chip).toBeVisible();
  await page.evaluate(() => (document.querySelector('#dialog') as HTMLDialogElement).showModal());
  await expect(page.locator('.dialog-scrim')).toBeVisible();
  // A modal makes the page inert to hit tests: probe paint order with the dialog open non-modally (the scrim still shows),
  // and with the scrim taking pointer events, so the topmost element at the chip's centre is what paints there.
  await page.evaluate(() => { const dialog = document.querySelector('#dialog') as HTMLDialogElement; dialog.close(); dialog.show(); });
  await expect(page.locator('.dialog-scrim')).toBeVisible();
  const top = await page.evaluate(() => {
    const scrim = document.querySelector<HTMLElement>('.dialog-scrim')!, box = document.querySelector('.computer-busy')!.getBoundingClientRect();
    scrim.style.pointerEvents = 'auto';
    const hit = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    scrim.style.pointerEvents = '';
    return hit?.closest('.computer-busy') ? 'chip' : hit?.className;
  });
  expect(top).toBe('dialog-scrim');
  const z = await page.evaluate(() => ['.computer-busy', 'dialog.computer-handoff', '.dialog-scrim'].map(sel => {
    const probe = document.querySelector(sel) ?? document.body.appendChild(Object.assign(document.createElement(sel.startsWith('dialog') ? 'dialog' : 'div'), { className: sel.split('.').pop()! }));
    return Number(getComputedStyle(probe).zIndex);
  }));
  expect(z[0]).toBeLessThan(z[2]);
  expect(z[1]).toBeLessThan(z[2]);
});

test('at 1440×940 a busy or held chip that clips a long app name carries the full line in its tip', async ({ page }) => {
  await page.setViewportSize({ width: 1440, height: 940 });
  await openComputerApp(page);
  const text = page.locator('.computer-busy .computer-busy-text');
  // Either the whole line fits, or its tooltip is the whole line.
  const readable = (line: string) => expect.poll(() => text.evaluate((el, line) => {
    const bare = (value?: string | null) => value?.replace(/[\u2068\u2069]/g, '');
    return bare(el.textContent) === line && (el.scrollWidth <= el.clientWidth || bare((el as HTMLElement).dataset.tip) === line);
  }, line)).toBe(true);
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Google Chrome', agent: 'Claude Code', busy: true }));
  await readable('Claude Code is using Google Chrome');
  await page.getByRole('group', { name: 'Computer use' }).getByRole('button', { name: /^Take over/ }).click();
  await readable('You have control of Google Chrome');
});

test('a batch that starts while Stop is in flight keeps Stop and Take over disabled until the call settles', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  const busy = (event: Record<string, unknown>) => page.evaluate(e => (window as any).__previewComputerBusy(e), event);
  // The preview holds computer_stop on a timer with this delay: the test captures that timer and releases it by hand.
  await page.evaluate(() => {
    const w = window as any, real = w.setTimeout.bind(w);
    w.__computerDelay = { computer_stop: 987_654 };
    w.setTimeout = (fn: () => void, ms?: number, ...rest: unknown[]) => ms === 987_654 ? (w.__releaseStop = fn, 0) : real(fn, ms, ...rest);
  });
  await busy({ app: 'Safari', agent: 'Codex', busy: true, id: 1 });
  const stop = chip.getByRole('button', { name: /^Stop:/ });
  const takeOver = chip.getByRole('button', { name: /^Take over:/ });
  await stop.click();
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseStop)).toBe('function');
  await expect(stop).toBeDisabled();
  await busy({ app: 'Notes', agent: 'Claude Code', busy: true, id: 2 });
  await shown(chip.locator('.computer-busy-text')).toBe('Codex is using Safari and 1 more app');
  await expect(stop).toBeDisabled();
  await expect(takeOver).toBeDisabled();
  await page.evaluate(() => (window as any).__releaseStop());
  await expect(page.locator('#toast')).toContainText('Stopped computer actions.');
  await expect(chip).toBeHidden();
  await busy({ app: 'Safari', agent: 'Codex', busy: true, id: 3 });
  await expect(stop).toBeEnabled();
  await expect(takeOver).toBeEnabled();
});

test('a batch that starts while Take over is in flight keeps Stop and Take over disabled until the reply', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  const busy = (event: Record<string, unknown>) => page.evaluate(e => (window as any).__previewComputerBusy(e), event);
  await page.evaluate(() => {
    const w = window as any, real = w.setTimeout.bind(w);
    w.__computerDelay = { computer_take_over: 987_654 };
    w.setTimeout = (fn: () => void, ms?: number, ...rest: unknown[]) => ms === 987_654 ? (w.__releaseTakeOver = fn, 0) : real(fn, ms, ...rest);
  });
  await busy({ app: 'Safari', agent: 'Codex', busy: true, id: 1 });
  const stop = chip.getByRole('button', { name: /^Stop:/ });
  const takeOver = chip.getByRole('button', { name: /^Take over:/ });
  await takeOver.click();
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseTakeOver)).toBe('function');
  await expect(stop).toBeDisabled();
  await expect(takeOver).toBeDisabled();
  await busy({ app: 'Notes', agent: 'Claude Code', busy: true, id: 2 });
  await shown(chip.locator('.computer-busy-text')).toBe('Codex is using Safari and 1 more app');
  await expect(stop).toBeDisabled();
  await expect(takeOver).toBeDisabled();
  await page.evaluate(() => (window as any).__releaseTakeOver());
  // Native held both apps (the second batch was running when it answered): the chip turns to the held state.
  await shown(chip.locator('.computer-busy-text')).toBe('You have control of Safari and Notes');
  await expect(chip.getByRole('button', { name: 'Let agents back in to Safari and Notes' })).toBeEnabled();
  await expect(takeOver).toBeHidden();
  await expect(stop).toBeHidden();
});

test('the busy chip isolates an RTL app name in its line', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'ספארי', agent: 'Codex', busy: true }));
  await expect(page.locator('.computer-busy .computer-busy-text')).toHaveText('⁨Codex⁩ is using ⁨ספארי⁩');
  await expect(page.getByRole('group', { name: 'Computer use' }).getByRole('button', { name: 'Stop: Codex is using ספארי' })).toBeVisible();
});

test('Take over that holds one of two apps keeps the other app\'s batch on the chip', async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 800 });
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await page.evaluate(() => { (window as any).__computerTakeOverReply = ['Safari']; });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Notes', agent: 'Claude Code', busy: true }));
  await chip.getByRole('button', { name: /^Take over/ }).focus();
  await page.keyboard.press('Enter');
  await shown(chip.locator('.computer-busy-text')).toBe('Claude Code is using Notes. You have control of Safari.');
  await expect(chip.getByRole('button', { name: 'Let agents back in to Safari' })).toBeFocused();
  await expect(chip.getByRole('button', { name: /^Stop:/ })).toBeEnabled();
  await expect(chip.getByRole('button', { name: /^Take over:/ })).toBeEnabled();
});

test('Take over that holds nothing while another batch runs keeps that batch on the chip', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await page.evaluate(() => { (window as any).__computerTakeOverReply = []; });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Notes', agent: 'Codex', busy: true }));
  await chip.getByRole('button', { name: /^Take over/ }).click();
  await expect.poll(() => calls(page, 'computer_take_over').then(list => list.length)).toBe(1);
  await page.waitForTimeout(BUSY_GRACE_MS + 300);
  await expect(chip).toBeVisible();
  await shown(chip.locator('.computer-busy-text')).toBe('Codex is using Notes');
  await expect(chip.getByRole('button', { name: /^Stop:/ })).toBeEnabled();
  await expect(chip.getByRole('button', { name: /^Let agents back in/ })).toBeHidden();
});

test('a Take over with no reply re-enables Stop and Take over after its deadline and says so', async ({ page }) => {
  test.setTimeout(30_000);
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await page.evaluate(() => { (window as any).__computerDelay = { computer_take_over: 600_000 }; });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  const stop = chip.getByRole('button', { name: /^Stop:/ });
  const takeOver = chip.getByRole('button', { name: /^Take over:/ });
  await takeOver.click();
  await expect(stop).toBeDisabled();
  await expect(page.locator('#toast')).toContainText('Couldn’t take over: Computer use didn’t answer in time.', { timeout: 8000 });
  await expect(stop).toBeEnabled();
  await expect(takeOver).toBeEnabled();
});

test('a Take over reply after its deadline shows the hold and clears the timeout toast', async ({ page }) => {
  test.setTimeout(30_000);
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  const toast = page.locator('#toast');
  const logged: string[] = [];
  page.on('console', message => { if (message.type() === 'error') logged.push(message.text()); });
  await page.evaluate(() => { (window as any).__computerDelay = { computer_take_over: 6000 }; });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  await chip.getByRole('button', { name: /^Take over:/ }).click();
  await expect(toast).toContainText('Couldn’t take over: Computer use didn’t answer in time.', { timeout: 8000 });
  await expect(chip.getByRole('button', { name: /^Stop:/ })).toBeEnabled();
  await expect(chip.getByRole('button', { name: /^Take over:/ })).toBeEnabled();
  await shown(chip.locator('.computer-busy-text')).toBe('You have control of Safari');
  await expect(chip.getByRole('button', { name: 'Let agents back in to Safari' })).toBeEnabled();
  // Dismissed as the reply lands, long before the toast's own timeout.
  await expect(toast.filter({ hasText: 'Couldn’t take over' })).toBeHidden({ timeout: 1000 });
  expect(logged.filter(line => line.includes('late take over'))).toEqual([]);
});

test('a late Take over reply after a Stop does not claim a hold', async ({ page }) => {
  test.setTimeout(30_000);
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  await page.evaluate(() => { (window as any).__computerDelay = { computer_take_over: 6000 }; });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  await chip.getByRole('button', { name: /^Take over:/ }).click();
  await expect(page.locator('#toast')).toContainText('Couldn’t take over: Computer use didn’t answer in time.', { timeout: 8000 });
  await page.evaluate(() => (window as any).__previewComputerStop());
  await expect(chip).toBeHidden();
  // The reply (native held Safari before the stop) lands now; the stop already ended that hold.
  await page.waitForTimeout(1500);
  await expect(chip).toBeHidden();
  expect(await page.evaluate(async () => (await (await import('/src/bridge.ts' as string)).call('computer_status', {})).held)).toEqual([]);
});

test('a fast Take over failure logs no late take over', async ({ page }) => {
  await openComputerApp(page);
  const chip = page.getByRole('group', { name: 'Computer use' });
  const logged: string[] = [];
  page.on('console', message => { if (message.type() === 'error') logged.push(message.text()); });
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  await page.evaluate(() => { (window as any).__computerFail = 'computer_take_over'; });
  await chip.getByRole('button', { name: /^Take over:/ }).click();
  await expect(page.locator('#toast')).toContainText('Couldn’t take over: Computer use isn’t responding.');
  await page.waitForTimeout(300);
  expect(logged.filter(line => line.includes('late take over'))).toEqual([]);
});
