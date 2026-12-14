import { expect, test, type Page } from '@playwright/test';
import { button, calls, composerSettled, open, option, panel, toggle } from './helpers';

// The first paint can be slow on a busy machine; what is under test is what happens after it.
test.setTimeout(60_000);

// Keep the Council describe so the WebKit config's title grep can select every Council test.
test.describe('Council', () => {
test('while off, a choice only sets what council starts with', async ({ page }) => {
  await open(page);
  await button(page).click();
  await option(page, 'target', '8.5').click();
  await expect(option(page, 'target', '8.5')).toHaveAttribute('aria-pressed', 'true');
  await expect(page.locator('#team-trigger')).toHaveAccessibleName('Team: off');
  expect(await calls(page)).toEqual([]);
  await toggle(page).click();
  await expect.poll(() => calls(page)).toEqual([{ target: 8.5, maxRounds: 10, reviewers: 0 }]);
});

test('a native error shows in the panel and the control returns to the true state', async ({ page }) => {
  await open(page, '/?council', { architect_set_council: 'Council refused by native.' });
  await button(page).click();
  await expect(option(page, 'target', '9.5')).toHaveAttribute('aria-pressed', 'true');
  await option(page, 'target', '8.0').click();
  await expect(panel(page).getByRole('alert')).toHaveText('Council was not changed: Council refused by native.');
  await expect(option(page, 'target', '9.5')).toHaveAttribute('aria-pressed', 'true');
  await expect(option(page, 'target', '8.0')).toHaveAttribute('aria-pressed', 'false');
  await toggle(page).click();
  await expect(toggle(page)).toBeChecked();
});

test('a refused team leaves the switch off and says why', async ({ page }) => {
  await open(page, '/', { architect_configure: 'Pause the task goal first.' });
  await button(page).click();
  await toggle(page).click();
  await expect(panel(page).getByRole('alert')).toHaveText('Council was not changed: Pause the task goal first.');
  await expect(toggle(page)).not.toBeChecked();
  expect(await calls(page)).toEqual([]);
});

test('Escape closes the panel and returns focus to the button', async ({ page }) => {
  await open(page);
  await button(page).focus();
  await page.keyboard.press('Enter');
  await expect(toggle(page)).toBeFocused();
  await expect(button(page)).toHaveAttribute('aria-expanded', 'true');
  await page.keyboard.press('Escape');
  await expect(panel(page)).toHaveCount(0);
  await expect(button(page)).toBeFocused();
  await expect(button(page)).toHaveAttribute('aria-expanded', 'false');
});

test('the open panel follows the thread, and a pending change stays with its own thread', async ({ page }) => {
  await open(page, '/', {}, 1500);
  await button(page).click();
  await toggle(page).click();
  await expect(toggle(page)).toBeChecked();
  await page.locator('.sidebar').getByText('Refine the navigation').click();
  await expect(panel(page)).toHaveCount(0);
  await expect(button(page)).toHaveAccessibleName('Council: off');
  await button(page).click();
  await expect(toggle(page)).not.toBeChecked();
  await page.keyboard.press('Escape');
  await page.locator('.sidebar').getByText('Make search feel instant').click();
  await expect(button(page)).toHaveAccessibleName('Council: on, target 9.0', { timeout: 15_000 });
});

test('Tab wraps inside the panel', async ({ page }) => {
  await open(page);
  await button(page).click();
  await expect(toggle(page)).toBeFocused();
  await page.keyboard.press('Shift+Tab');
  // The last control is the remembered "Turn on for new threads".
  await expect(panel(page).getByLabel('Start new threads with Council on')).toBeFocused();
  await page.keyboard.press('Tab');
  await expect(toggle(page)).toBeFocused();
});

test('the panel follows its button when the window resizes', async ({ page }) => {
  await open(page);
  await button(page).click();
  await expect(panel(page)).toBeVisible();
  await page.setViewportSize({ width: 900, height: 800 });
  await expect.poll(async () => {
    const [b, p] = await Promise.all([button(page).boundingBox(), panel(page).boundingBox()]);
    return Math.abs((b!.x + b!.width / 2) - Math.min(900 - 12 - p!.width / 2, Math.max(12 + p!.width / 2, p!.x + p!.width / 2))) < 2 && p!.x + p!.width <= 900 - 11 && p!.y + p!.height <= b!.y;
  }).toBe(true);
});

test('a refusal that lands after the panel closed is read aloud and shown on the next open', async ({ page }) => {
  await open(page, '/?council', { architect_set_council: 'Council refused by native.' }, 800);
  await button(page).click();
  await option(page, 'target', '8.0').click();
  await page.keyboard.press('Escape');
  await expect(panel(page)).toHaveCount(0);
  await expect(page.locator('#composer-live')).toHaveText('Council was not changed: Council refused by native.');
  await button(page).click();
  await expect(panel(page).getByRole('alert')).toHaveText('Council was not changed: Council refused by native.');
  await expect(option(page, 'target', '9.5')).toHaveAttribute('aria-pressed', 'true');
  await page.keyboard.press('Escape');
  await button(page).click();
  await expect(panel(page).getByRole('alert')).toBeHidden();
});

test('an IME cancelling its composition keeps its Escape', async ({ page }) => {
  await open(page);
  await button(page).click();
  await expect(panel(page)).toBeVisible();
  const kept = await page.evaluate(() => {
    const event = new KeyboardEvent('keydown', { key: 'Escape', isComposing: true, bubbles: true, cancelable: true });
    document.activeElement!.dispatchEvent(event);
    return !event.defaultPrevented;
  });
  expect(kept).toBe(true);
  await expect(panel(page)).toBeVisible();
});

test("one thread's slow change does not hold up another's, and the copy says when a team turns on", async ({ page }) => {
  await open(page, '/?council', {}, 4000, 'session-1');
  await button(page).click();
  await expect(panel(page).locator('#council-about')).not.toContainText('Starts a team');
  await option(page, 'target', '9.0').click();
  await page.keyboard.press('Escape');
  await page.locator('.sidebar').getByText('Refine the navigation').click();
  await button(page).click();
  await expect(panel(page).locator('#council-about')).toHaveText('Reviewers score the work until all reach your target. Starts a team; these become your defaults.');
  await toggle(page).click();
  // Session 1's call is still waiting out its 4 s; this one does not queue behind it.
  await expect(button(page)).toHaveAccessibleName('Council: on, target 9.0', { timeout: 3000 });
});

test('turning Council on with no team redraws the composer once the team starts', async ({ page }) => {
  await open(page);
  // A same-thread redraw keeps #composer and #prompt connected (preserving native IME, undo and selection)
  // while replacing the composer's sibling controls (including the toolbar) around .composer-input.
  await page.locator('#composer').evaluate(form => { form.dataset.before = 'yes'; });
  await page.locator('#prompt').evaluate(prompt => { prompt.dataset.before = 'yes'; });
  await page.locator('#composer .composer-toolbar').evaluate(bar => { bar.dataset.before = 'yes'; });
  await button(page).click();
  await toggle(page).click();
  await expect(page.locator('#team-trigger')).toHaveAccessibleName(/: on$/);
  await expect(page.locator('#composer .composer-toolbar')).not.toHaveAttribute('data-before', 'yes');
  await expect(page.locator('#composer')).toHaveAttribute('data-before', 'yes');
  await expect(page.locator('#prompt')).toHaveAttribute('data-before', 'yes');
});

test('the note says what the settings do while Council is off', async ({ page }) => {
  await open(page);
  await button(page).click();
  // The header's description says it, after what Council does.
  await expect(panel(page).locator('#council-about')).toContainText('these become your defaults');
  await expect(panel(page).locator('[data-field="maxRounds"] button')).toHaveText(['3', '5', '10', '25']);
  await toggle(page).click();
  await expect(panel(page).locator('#council-about')).toContainText('Uses more of your plan');
});

test('a native value outside the segment shows as a selected extra option', async ({ page }) => {
  await open(page, '/?council=limit');
  await button(page).click();
  await expect(panel(page).getByText('Max rounds', { exact: true })).toBeVisible();
  const extra = panel(page).locator('[data-field="maxRounds"] [data-extra]');
  await expect(extra).toHaveText('2');
  await expect(extra).toHaveAttribute('aria-pressed', 'true');
  await expect(panel(page).locator('[data-field="maxRounds"] [aria-pressed="true"]')).toHaveCount(1);
  await option(page, 'maxRounds', '5').click();
  await expect(extra).toHaveCount(0);
});

test('targets run from 7 to 10', async ({ page }) => {
  await open(page);
  await button(page).click();
  await expect(panel(page).locator('[data-field="target"] button')).toHaveText(['7.0', '8.0', '8.5', '9.0', '9.5', '10.0']);
});

test('switching threads while the team starts says nothing went wrong', async ({ page }) => {
  await open(page, '/', {}, 0, '', { architect_profiles: 1500 });
  await button(page).click();
  await toggle(page).click();
  await page.locator('.sidebar').getByText('Refine the navigation').click();
  await page.waitForTimeout(2500);
  await expect(page.locator('#composer-live')).not.toContainText('could not start');
  await page.locator('.sidebar').getByText('Make search feel instant').click();
  await button(page).click();
  await expect(panel(page).getByRole('alert')).toBeHidden();
});

test('a canceled no-team enable clears busy and optimistic state and allows retry', async ({ page }) => {
  await open(page);
  // Hold setup before it can create a team, then cancel it by leaving the thread.
  await page.evaluate(() => {
    (window as any).__hold = { architect_profiles: new Promise<void>(resolve => { (window as any).__releaseProfiles = resolve; }) };
  });
  await button(page).click();
  await toggle(page).click();
  await expect(button(page)).toHaveAttribute('aria-busy', 'true');
  await expect(toggle(page)).toBeChecked();
  await page.locator('.sidebar').getByText('Refine the navigation').click();
  await expect(panel(page)).toHaveCount(0);
  await page.evaluate(async () => {
    (window as any).__releaseProfiles();
    await new Promise(resolve => setTimeout(resolve, 100));
  });
  await page.locator('.sidebar').getByText('Make search feel instant').click();
  await expect(button(page)).toHaveAttribute('aria-busy', 'false');
  await expect(button(page)).toHaveAccessibleName('Council: off');
  await button(page).click();
  await expect(toggle(page)).not.toBeChecked();
  await expect(panel(page).getByRole('alert')).toBeHidden();
  expect(await calls(page)).toEqual([]);
  await toggle(page).click();
  await expect(button(page)).toHaveAccessibleName('Council: on, target 9.0');
  await expect(button(page)).toHaveAttribute('aria-busy', 'false');
  await expect(toggle(page)).toBeChecked();
  expect(await calls(page)).toEqual([{ target: 9.0, maxRounds: 10, reviewers: 0 }]);
});

test('copy: Auto is the lead picking reviewers, and an open round says so far', async ({ page }) => {
  await open(page, '/?council');
  await button(page).click();
  await expect(panel(page).locator('#council-about')).toContainText('Uses more of your plan.');
  await expect(option(page, 'reviewers', 'Auto: the lead picks reviewers for the work')).toHaveAttribute('data-tip', 'Auto: the lead picks reviewers for the work');
  await expect(panel(page).locator('.council-lowest')).toHaveText(' · lowest so far 9.2');
});

test('"Turn on for new threads" starts Council with the first send of a new thread', async ({ page }) => {
  await open(page);
  await button(page).click();
  await panel(page).getByLabel('Start new threads with Council on').check();
  expect(JSON.parse(await page.evaluate(() => localStorage.getItem('pandacode.council') ?? '{}')).newThreads).toBe(true);
  await page.keyboard.press('Escape');
  await page.locator('.new-task-button').click();
  await composerSettled(page);
  await page.getByRole('textbox', { name: 'Message your coding agent' }).fill('Add a search box');
  await page.getByRole('textbox', { name: 'Message your coding agent' }).press('Enter');
  await expect.poll(() => calls(page)).toEqual([{ target: 9, maxRounds: 10, reviewers: 0 }]);
  await expect.poll(() => page.evaluate(() => (window as any).__councilStarts ?? [])).toEqual(['Add a search box']);
});

test('turning off the default sends a plain first message in the submit handler', async ({ page }) => {
  await page.route('**/src/bridge.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = 'if (preview) return (await previewImport()).invoke(command, args);';
    expect(source).toContain(marker);
    await route.fulfill({ response, body: source.replace(marker, `if (preview) {
      (window.__firstSendCalls ??= []).push(command);
      const transport = await previewImport();
      if (command === 'send_message') window.__firstSendPrompt = document.querySelector('#prompt')?.value;
      return transport.invoke(command, args);
    }`) });
  });
  await open(page);
  await button(page).click();
  const setting = panel(page).getByLabel('Start new threads with Council on');
  await setting.check();
  await setting.uncheck();
  await page.keyboard.press('Escape');
  await page.locator('.new-task-button').click();
  await composerSettled(page);
  await page.locator('#prompt').fill('Add a search box');
  const immediate = await page.locator('#composer').evaluate(form => {
    const w = window as Window & { __firstSendCalls: string[] };
    w.__firstSendCalls = [];
    (form as HTMLFormElement).requestSubmit();
    return [...w.__firstSendCalls];
  });
  expect(immediate[0]).toBe('send_message');
  expect(immediate.filter(command => command.startsWith('architect_'))).toEqual([]);
  expect(await page.evaluate(() => (window as Window & { __firstSendPrompt?: string }).__firstSendPrompt)).toBe('Add a search box');
});

test('with Classic team setup, enabling Council on a thread with no team opens that setup', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.teamClassic', 'true'));
  await open(page);
  await button(page).click();
  await toggle(page).click();
  await expect(page.locator('.architect-setup-popover')).toBeVisible();
  await expect(panel(page)).toHaveCount(0);
  expect(await calls(page)).toEqual([]);
});

test('panel hierarchy: one description, labels in text ink, a footer checkbox for new threads, and it fits 1280x820', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 820 });
  await open(page, '/?council');
  await button(page).click();
  const intro = await panel(page).locator('#council-about').textContent();
  // What Council does, then what it costs: two sentences, one paragraph.
  expect(intro!.trim().split(/[.!?](\s|$)/).filter(part => part && part.trim()).length).toBe(2);
  expect(await panel(page).locator('p:not(.council-error):not([hidden])').count()).toBe(1);
  const [label, ink, weight] = await panel(page).locator('#council-target').evaluate(node => [getComputedStyle(node).color, getComputedStyle(document.querySelector('.council-panel-head label')!).color, Number(getComputedStyle(node).fontWeight)]);
  expect(label).toBe(ink); expect(weight).toBeGreaterThanOrEqual(500);
  // Saver's footer pattern: a small checkbox row.
  await expect(panel(page).locator('div.council-foot').getByRole('checkbox', { name: 'Start new threads with Council on' })).toBeVisible();
  // Saver's width (its layout width; the opening scale is presentation).
  expect(await panel(page).evaluate(node => node.offsetWidth)).toBe(300);
  // The description is at most two lines, and "10.0" keeps clear of its segment's edges.
  expect(await panel(page).locator('#council-about').evaluate(node => Math.round(node.getBoundingClientRect().height / parseFloat(getComputedStyle(node).lineHeight)))).toBeLessThanOrEqual(2);
  expect(await option(page, 'target', '10.0').evaluate(node => { const range = document.createRange(); range.selectNodeContents(node); const text = range.getBoundingClientRect(), box = node.getBoundingClientRect(); return Math.min(text.left - box.left, box.right - text.right); })).toBeGreaterThanOrEqual(6);
  expect(await panel(page).evaluate(node => node.scrollHeight <= node.clientHeight)).toBe(true);
});

async function newThreadsOn(page: Page): Promise<void> {
  await button(page).click();
  await panel(page).getByLabel('Start new threads with Council on').check();
  await page.keyboard.press('Escape');
  await page.locator('.new-task-button').click();
  await composerSettled(page);
}

test('with Classic team setup, a first send starts no automatic team for Council', async ({ page }) => {
  await page.addInitScript(() => localStorage.setItem('pandacode.teamClassic', 'true'));
  await open(page);
  await newThreadsOn(page);
  await page.getByRole('textbox', { name: 'Message your coding agent' }).fill('Add a search box');
  await page.getByRole('textbox', { name: 'Message your coding agent' }).press('Enter');
  await page.waitForTimeout(800);
  expect(await calls(page)).toEqual([]);
  expect(await page.evaluate(() => (window as any).__councilStarts ?? [])).toEqual([]);
});

test('a second Enter while Council turns on for the first send sends nothing more', async ({ page }) => {
  await open(page);
  await newThreadsOn(page);
  // The team's start waits on a request the test holds, then releases: no timers.
  await page.evaluate(() => { (window as any).__hold = { architect_profiles: new Promise(done => { (window as any).__release = done; }) }; });
  const prompt = page.getByRole('textbox', { name: 'Message your coding agent' });
  await prompt.fill('Add a search box');
  await prompt.press('Enter');
  await prompt.press('Enter');
  await page.evaluate(() => (window as any).__release());
  await expect.poll(() => page.evaluate(() => (window as any).__councilStarts ?? [])).toEqual(['Add a search box']);
  expect(await calls(page)).toHaveLength(1);
});

test('a failed first-send enable is shown, and the message still goes', async ({ page }) => {
  // Every toast shown is recorded, so a toast that auto-hides or is replaced still counts: no timing.
  await page.addInitScript(() => {
    (window as any).__toasts = [];
    new MutationObserver(records => { for (const record of records) for (const node of record.addedNodes) if (node instanceof HTMLElement && node.matches('.toast, .toast *')) (window as any).__toasts.push(node.textContent); })
      .observe(document, { subtree: true, childList: true, characterData: true });
    // A reused toast changes its text in place: read it on any change too.
    new MutationObserver(() => { const text = document.querySelector('.toast')?.textContent; if (text) (window as any).__toasts.push(text); }).observe(document, { subtree: true, childList: true, characterData: true });
  });
  await open(page, '/', { architect_set_council: 'Council is unavailable.' });
  await newThreadsOn(page);
  await page.getByRole('textbox', { name: 'Message your coding agent' }).fill('Add a search box');
  await page.getByRole('textbox', { name: 'Message your coding agent' }).press('Enter');
  await expect.poll(() => page.evaluate(() => (window as any).__toasts.join('\n'))).toContain('Council did not turn on: Council is unavailable.');
  await expect.poll(() => page.evaluate(() => (window as any).__councilStarts ?? [])).toEqual(['Add a search box']);
});

const ready = (page: Page) => expect(page.locator('html')).toHaveAttribute('data-ready', '');

test('each segmented row is one Tab stop: arrows, Home and End move focus only, Enter or Space picks', async ({ page }) => {
  await open(page, '/?council');
  await button(page).click();
  for (const field of ['target', 'maxRounds', 'reviewers']) expect(await panel(page).locator(`[data-field="${field}"] button[tabindex="0"]`).count()).toBe(1);
  await option(page, 'target', '9.5').focus();
  await page.keyboard.press('ArrowRight');
  await expect(option(page, 'target', '10.0')).toBeFocused();
  await expect(option(page, 'target', '10.0')).toHaveAttribute('tabindex', '0');
  await page.keyboard.press('Home');
  await expect(option(page, 'target', '7.0')).toBeFocused();
  await page.keyboard.press('End');
  await expect(option(page, 'target', '10.0')).toBeFocused();
  expect(await calls(page)).toEqual([]);
  await expect(option(page, 'target', '9.5')).toHaveAttribute('aria-pressed', 'true');
  await page.keyboard.press('Enter');
  await expect.poll(() => calls(page).then(list => list.at(-1)?.target)).toBe(10);
});

test('the panel places itself again when its content changes', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 640 });
  await open(page);
  await button(page).click();
  await toggle(page).click();
  await expect(toggle(page)).toBeChecked();
  const [p, b] = await Promise.all([panel(page).boundingBox(), button(page).boundingBox()]);
  expect(p!.y).toBeGreaterThanOrEqual(0);
  expect(p!.y + p!.height).toBeLessThanOrEqual(b!.y);
});

test('an open tooltip follows the composer button when its name changes', async ({ page }) => {
  await open(page, '/?council');
  await button(page).hover();
  await expect(page.locator('.tip-bubble.tip-visible')).toHaveText('Council: Round 2 of 10 · reviewing');
  await page.evaluate(() => (window as any).__councilSeat({ round: 2, lens: 'User experience', score: 8.6 }));
  // Every seat of round 2 is scored now, so the round is complete (the mock moves on like native).
  await expect(page.locator('.tip-bubble.tip-visible')).toHaveText('Council: Round 2 of 10 · fixing');
});

test('in forced colours a switch shows on and off', async ({ page }) => {
  await page.emulateMedia({ forcedColors: 'active' });
  await open(page, '/?council');
  await button(page).click();
  const on = await toggle(page).evaluate(node => getComputedStyle(node).backgroundColor);
  await toggle(page).click(); await expect(toggle(page)).not.toBeChecked();
  const off = await toggle(page).evaluate(node => getComputedStyle(node).backgroundColor);
  expect(on).not.toBe(off);
  if (process.env.COUNCIL_SHOTS) { await page.waitForTimeout(250); await panel(page).screenshot({ path: '/tmp/pandacode-council/forced-switches.png' }); }
});

/** Every Web Animation a Council element starts: its class, whether it was on screen in a visible window, and the
 *  animation itself, so its start time tells one play (a rebuilt node joining it) from a replay. */
const plays = (page: Page): Promise<{ starts: Record<string, number>; hidden: string[] }> => page.evaluate(async () => {
  await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
  const log = (window as any).__log.splice(0) as { name: string; visible: boolean; animation: Animation }[], starts: Record<string, number[]> = {};
  for (const { name, animation } of log) (starts[name] ??= []).push(Number(animation.startTime ?? 0));
  // A node that joins a running animation starts within a frame or two of it; a replay starts later.
  const separate = (times: number[]) => times.sort((a, b) => a - b).filter((time, index) => index === 0 || time - times[index - 1] > 50).length;
  return { starts: Object.fromEntries(Object.entries(starts).map(([name, times]) => [name, separate(times)])), hidden: log.filter(entry => !entry.visible).map(entry => entry.name) };
});

test('Auto is explained, the off note is plain, and the button is busy while a switch is on its way', async ({ page }) => {
  await open(page, '/?council', {}, 1500);
  await button(page).click();
  await expect(option(page, 'reviewers', 'Auto: the lead picks reviewers for the work')).toHaveAttribute('aria-pressed', 'true');
  await expect(option(page, 'reviewers', 'Auto: the lead picks reviewers for the work')).toHaveAttribute('data-tip', 'Auto: the lead picks reviewers for the work');
  await option(page, 'reviewers', '3').click();
  await expect(button(page)).toHaveAttribute('aria-busy', 'true');
  await expect(button(page)).toHaveAttribute('aria-busy', 'false', { timeout: 5000 });
});

test('Tab and Shift+Tab stay inside the panel through every control, from any of them (WebKit too)', async ({ page }) => {
  await open(page, '/?council');
  await button(page).click();
  await expect(toggle(page)).toBeFocused();
  const where = () => page.evaluate(() => { const active = document.activeElement as HTMLElement; return active.closest('.council-panel') ? (active.classList.contains('council-switch') ? 'switch' : active.classList.contains('council-new-threads') ? 'new' : active.closest<HTMLElement>('[data-field]')!.dataset.field!) : `outside:${active.tagName}`; });
  const order = ['switch', 'target', 'maxRounds', 'reviewers', 'new'];
  const seen: string[] = [];
  for (let step = 0; step < order.length; step++) { seen.push(await where()); await page.keyboard.press('Tab'); }
  expect(seen).toEqual(order);
  expect(await where()).toBe('switch');
  for (const start of order) {
    for (const key of ['Tab', 'Shift+Tab']) {
      // Start on that control, then go round twice.
      for (let step = 0; step < order.length && await where() !== start; step++) await page.keyboard.press('Tab');
      expect(await where()).toBe(start);
      for (let step = 0; step < order.length * 2; step++) { await page.keyboard.press(key); expect(await where()).not.toMatch(/^outside/); }
      expect(await where()).toBe(start);
    }
  }
  expect(await panel(page).locator('.council-new-threads').getAttribute('tabindex')).toBe('0');
  expect(await toggle(page).getAttribute('tabindex')).toBe('0');
});

test('at 900×420 the composer panel fits above its button without scrolling', async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 420 });
  await open(page, '/?council');
  await composerSettled(page);
  await button(page).click();
  await expect(panel(page)).toBeVisible();
  expect(await panel(page).evaluate(node => node.scrollHeight <= node.clientHeight)).toBe(true);
});

test('with Council on and nothing reviewed yet, the panel says so quietly', async ({ page }) => {
  await open(page, '/');
  await button(page).click();
  await toggle(page).click();
  await expect(toggle(page)).toBeChecked();
  await expect(panel(page).locator('.council-idle')).toHaveText('No changes to review yet');
  await toggle(page).click();
  await expect(panel(page).locator('.council-idle')).toBeHidden();
});

test('panel readability: the footer is meta size, and the panel is near-opaque over the card', async ({ page }) => {
  await open(page, '/?council=asking');
  await button(page).click();
  const [foot, meta] = await panel(page).locator('.council-new').evaluate(node => { const probe = document.createElement('span'); probe.style.fontSize = 'var(--type-meta)'; node.append(probe); const sizes = [getComputedStyle(node).fontSize, getComputedStyle(probe).fontSize]; probe.remove(); return sizes; });
  expect(foot).toBe(meta);
  const alpha = await panel(page).evaluate(node => { const n = getComputedStyle(node).backgroundColor.match(/[\d.]+/g)!.map(Number); return n.length > 3 ? n[3] : 1; });
  expect(alpha).toBeGreaterThanOrEqual(0.9);
});

test('turning Council on and a refusal are read aloud, even with the panel open', async ({ page }) => {
  await open(page);
  await button(page).click(); await toggle(page).click();
  await expect(page.locator('#composer-live')).toContainText('Council is on. Target 9.0.');
  await open(page, '/?council', { architect_set_council: 'Council refused by native.' });
  await button(page).click();
  await option(page, 'target', '8.0').click();
  await expect(panel(page).locator('.council-error')).toBeVisible();
  await expect(page.locator('#composer-live')).toContainText('Council was not changed: Council refused by native.');
});
});
