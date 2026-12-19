import { expect, test } from '@playwright/test';
import { prompt, settings, calls, approval, openApp, computerUiArmed, openComputerApp as openComputerUi, handoff, watchTimedOut, sawTimedOut, PAUSED } from './computer-use-helpers';
import type { Page } from '@playwright/test';

/** Boot may focus the composer (focusPromptOnBoot), and a prompt opened over a focused composer leaves focus there:
 *  start with nothing focused so Deny takes focus after the guard. Typing specs click the composer themselves. */
async function openComputerApp(page: Page): Promise<void> {
  await openComputerUi(page);
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
}

for (const [label, decision] of [['Allow once', 'once'], ['Allow for this task', 'session'], ['Always allow', 'always'], ['Deny', 'deny']] as const) {
  test(`computer approval answers ${decision}`, async ({ page }) => {
    await openComputerApp(page);
    const id = await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes' }));
    const dialog = approval(page);
    await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Notes' })).toBeVisible();
    await expect(dialog).toContainText('Make search feel instant');
    await dialog.getByRole('button', { name: label, exact: true }).click();
    await expect(dialog).toBeHidden();
    await expect.poll(() => calls(page, 'computer_approval_answer')).toEqual([{ id, decision }]);
  });
}

test('computer approval queues requests and Escape denies', async ({ page }) => {
  await openComputerApp(page);
  const [first, second] = await page.evaluate(() => [
    (window as any).__previewComputerApproval({ app: 'Notes', taskTitle: 'Write the notes' }),
    (window as any).__previewComputerApproval({ app: 'Safari' }),
  ]);
  const dialog = approval(page);
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Notes' })).toBeVisible();
  await expect(dialog).toContainText('Write the notes');
  await expect(dialog).toContainText('1 more waiting');
  await expect(dialog).toHaveAccessibleDescription(/can read windows in Notes and click/);
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Safari' })).toBeVisible();
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeFocused();
  await expect(dialog.locator('[aria-live]')).toHaveText('Next request: Claude Code wants to use Safari');
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect.poll(() => calls(page, 'computer_approval_answer')).toEqual([{ id: first, decision: 'deny' }, { id: second, decision: 'deny' }]);
});

test('computer approval keeps the request when an allow fails', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => { (window as any).__computerFail = 'computer_approval_answer'; (window as any).__previewComputerApproval({}); });
  const dialog = approval(page);
  await dialog.getByRole('button', { name: 'Allow once', exact: true }).click();
  await expect(dialog.getByRole('alert')).toHaveText('Computer use isn’t responding.');
  await expect(dialog.getByRole('button', { name: 'Allow once', exact: true })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(dialog).toBeHidden();
});

test('computer approval counts down and shows a timeout before closing', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ expiresAt: Date.now() + 65_000 }));
  const dialog = approval(page);
  await expect(dialog.locator('.computer-countdown-clock')).toHaveText(/^1:0\d left$/);
  await expect(dialog.locator('.computer-countdown-clock')).toHaveAttribute('aria-hidden', 'true');
  await expect(dialog.locator('.computer-countdown-text')).toHaveText('About a minute left to answer.');
  await page.evaluate(() => (window as any).__previewComputerApprovalDone('approval-1'));
  await expect(dialog).toBeHidden();
  await page.evaluate(() => (window as any).__previewComputerApproval({ expiresAt: Date.now() + 1500 }));
  await expect(dialog.getByRole('alert')).toHaveText('Timed out. The agent was told the request timed out.');
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeDisabled();
  await expect(dialog).toBeHidden();
  expect(await calls(page, 'computer_approval_answer')).toEqual([]);
});

test('computer approval uses the real modal surface', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({}));
  const sheet = approval(page).locator('.computer-approval-glass');
  const look = await sheet.evaluate(element => { const style = getComputedStyle(element); return { filter: style.backdropFilter, border: style.borderTopColor }; });
  expect(look.filter).toBe('none');
  expect(look.border).toBe('rgba(0, 0, 0, 0)');
});

test('computer approval closes when native settles the request first', async ({ page }) => {
  await openComputerApp(page);
  const [first, second] = await page.evaluate(() => [(window as any).__previewComputerApproval({ app: 'Notes' }), (window as any).__previewComputerApproval({ app: 'Safari' })]);
  const dialog = approval(page);
  await expect(dialog).toContainText('1 more waiting');
  await page.evaluate(id => (window as any).__previewComputerApprovalDone(id), second);
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Notes' })).toBeVisible();
  await expect(dialog).not.toContainText('more waiting');
  await page.evaluate(id => (window as any).__previewComputerApprovalDone(id), first);
  await expect(dialog).toBeHidden();
  expect(await calls(page, 'computer_approval_answer')).toEqual([]);
});

test('computer approval puts the widest scope apart on the left and focuses Deny', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  const dialog = approval(page);
  const buttons = dialog.locator('.computer-approval-actions').getByRole('button');
  // Stop all is last in Tab order but sits in the footer's leading slot, a quiet text button.
  await expect(buttons).toHaveText(['Always allow', 'Deny', 'Allow once', 'Allow for this task', 'Stop all']);
  const stopAll = (await buttons.nth(4).boundingBox())!;
  expect(stopAll.x).toBeLessThan((await buttons.nth(0).boundingBox())!.x);
  expect(await buttons.nth(4).evaluate(node => getComputedStyle(node).backgroundColor)).toBe('rgba(0, 0, 0, 0)');
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeFocused();
  const always = (await buttons.nth(0).boundingBox())!, deny = (await buttons.nth(1).boundingBox())!, task = (await buttons.nth(3).boundingBox())!;
  expect(always.x).toBeLessThan(deny.x);
  // Right-aligned: the gap opens between the tertiary button and Deny.
  expect(deny.x - (always.x + always.width)).toBeGreaterThan(16);
  expect(task.x).toBeGreaterThan(deny.x);
});

test('computer approval names the stop hotkey only while it is registered', async ({ page }) => {
  await openComputerApp(page);
  // Prompts only come while computer use is on, which is when native holds the hotkey.
  await page.evaluate(() => { (window as any).__previewComputerStatus({ enabled: true }); (window as any).__previewComputerApproval({ app: 'Notes', agent: 'Codex' }); });
  const dialog = page.getByRole('dialog', { name: 'Codex wants to use Notes' });
  await expect(dialog.locator('.computer-approval-note')).toContainText('⌃⌥⌘⎋ stops it.');
  await expect(dialog).not.toContainText('Ctrl+Opt+Cmd+Esc');
  await page.evaluate(() => (window as any).__previewComputerStatus({ hotkey: { registered: false, label: '⌃⌥⌘⎋' } }));
  await expect(dialog.locator('.computer-approval-note')).not.toContainText('stops it');
});

test('computer approval keeps a failed answer’s error with its own request', async ({ page }) => {
  await openComputerApp(page);
  const [first] = await page.evaluate(() => { (window as any).__computerFail = 'computer_approval_answer'; return [(window as any).__previewComputerApproval({ app: 'Notes' }), (window as any).__previewComputerApproval({ app: 'Safari' })]; });
  const dialog = approval(page);
  await dialog.getByRole('button', { name: 'Allow once', exact: true }).click();
  await expect(dialog.getByRole('alert')).toHaveText('Computer use isn’t responding.');
  await page.evaluate(id => (window as any).__previewComputerApprovalDone(id), first);
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Safari' })).toBeVisible();
  await expect(dialog.locator('.computer-approval-error')).toBeHidden();
});

test('computer approval holds its buttons briefly when the next request replaces the shown one', async ({ page }) => {
  await openComputerApp(page);
  const [first, second] = await page.evaluate(() => [(window as any).__previewComputerApproval({ app: 'Notes' }), (window as any).__previewComputerApproval({ app: 'Safari' })]);
  const dialog = approval(page);
  await expect(dialog.getByRole('button', { name: 'Allow once', exact: true })).toBeEnabled();
  // Checked in the page, in the same task that swaps the request in, so a slow runner cannot outlast the guard first:
  // a second click aimed at Notes' button lands on a disabled one, not on Safari's allow.
  const guarded = await page.evaluate(() => new Promise<{ disabled: boolean[]; title: string }>(resolve => {
    const root = document.querySelector('dialog.computer-approval')!;
    const observer = new MutationObserver(() => {
      const title = root.querySelector('#computer-approval-title')?.textContent ?? '';
      if (!title.includes('Safari')) return;
      observer.disconnect();
      const buttons = [...root.querySelectorAll<HTMLButtonElement>('button[data-decision]')];
      buttons.find(button => button.dataset.decision === 'once')!.click();
      resolve({ disabled: buttons.map(button => button.disabled), title });
    });
    observer.observe(root, { childList: true, subtree: true, characterData: true });
    root.querySelector<HTMLButtonElement>('button[data-decision="once"]')!.click();
  }));
  expect(guarded).toEqual({ disabled: [true, true, true, true], title: 'Claude Code wants to use Safari' });
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeEnabled();
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeFocused();
  await expect.poll(() => calls(page, 'computer_approval_answer')).toEqual([{ id: first, decision: 'once' }]);
  await dialog.getByRole('button', { name: 'Deny' }).click();
  await expect(dialog).toBeHidden();
  await expect.poll(() => calls(page, 'computer_approval_answer')).toEqual([{ id: first, decision: 'once' }, { id: second, decision: 'deny' }]);
});

test('computer approval keeps a fast second Escape for the next request', async ({ page }) => {
  await openComputerApp(page);
  const [first, second] = await page.evaluate(() => {
    (window as any).__computerDelay = { computer_approval_answer: 200 };
    return [(window as any).__previewComputerApproval({ app: 'Notes' }), (window as any).__previewComputerApproval({ app: 'Safari' })];
  });
  const dialog = approval(page);
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeFocused();
  await page.keyboard.press('Escape');
  await page.keyboard.press('Escape');
  await expect(dialog.locator('[aria-live]')).toHaveText('Sending…');
  await expect(dialog).toBeHidden();
  await expect.poll(() => calls(page, 'computer_approval_answer')).toEqual([{ id: first, decision: 'deny' }, { id: second, decision: 'deny' }]);
});

test('computer approval fits its four buttons on one row and explains Always allow', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  const dialog = approval(page);
  const top = async (name: string) => (await dialog.getByRole('button', { name, exact: true }).boundingBox())!.y;
  expect(await top('Allow for this task')).toBe(await top('Deny'));
  expect(await top('Always allow')).toBe(await top('Deny'));
  await expect(dialog.getByRole('button', { name: 'Always allow' })).toHaveAccessibleDescription('In every task. Still asks when you’re away.');
});

test('computer approval words a read-only request and a use request apart, and Settings marks read-only apps', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes', scope: 'view' }));
  const dialog = approval(page);
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to read Notes' })).toBeVisible();
  await expect(dialog.locator('.computer-approval-note')).toContainText('but not click or type');
  await dialog.getByRole('button', { name: 'Always allow', exact: true }).click();
  await expect(dialog).toBeHidden();
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Safari', bundleId: 'com.apple.Safari', scope: 'act' }));
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Safari' })).toBeVisible();
  await expect(dialog.locator('.computer-approval-note')).toContainText('click, type and scroll');
  await dialog.getByRole('button', { name: 'Always allow', exact: true }).click();
  await expect(dialog).toBeHidden();

  await page.keyboard.press('Meta+,');
  await settings(page).getByRole('tab', { name: 'Tools', exact: true }).click();
  await settings(page).getByRole('tab', { name: 'Computer use', exact: true }).click();
  const tab = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  await expect(tab.locator('.computer-app[data-scope="view"]')).toContainText('Notes');
  await expect(tab.locator('.computer-app[data-scope="view"] .computer-app-scope')).toHaveText('Read only');
  await expect(tab.locator('.computer-app[data-scope="act"]')).toHaveCount(2);
  await expect(tab.locator('.computer-app[data-scope="act"] .computer-app-scope')).toHaveCount(0);
});

test('computer approval holds a failed Always allow save without a native done event, then shows the next request', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => { (window as any).__computerFail = 'computer_approval_answer'; (window as any).__previewComputerApproval({ app: 'Notes' }); });
  const dialog = approval(page);
  // Queued after the first is shown, so it was waiting behind it the whole time.
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Notes' })).toBeVisible();
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Safari' }));
  await expect(dialog.locator('.computer-approval-live')).toHaveText('1 more waiting');
  await dialog.getByRole('button', { name: 'Always allow', exact: true }).click();
  // Native rejects with why (one prefix) and sends no computer-approval-done: the prompt holds on its own.
  await expect(dialog.getByRole('alert')).toHaveText('Allowed for this task, but not remembered: Couldn’t write settings.');
  for (const name of ['Always allow', 'Deny', 'Allow once', 'Allow for this task']) await expect(dialog.getByRole('button', { name, exact: true })).toBeDisabled();
  await page.waitForTimeout(1500);
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Notes' })).toBeVisible();
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Safari' })).toBeVisible({ timeout: 6000 });
  await expect(dialog).not.toContainText('Timed out');
  const left = await dialog.locator('.computer-countdown-clock').textContent();
  const [m, sec] = left!.replace(' left', '').split(':').map(Number);
  expect(m * 60 + sec).toBeGreaterThan(100);
  await expect.poll(async () => (await calls(page, 'computer_approval_answer')).length).toBe(1);
});

test('computer approval opening while the user types never takes the keystrokes', async ({ page }) => {
  await openComputerApp(page);
  const composer = prompt(page);
  await composer.click();
  await page.keyboard.type('please fix the');
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  await page.keyboard.type(' bug');
  const dialog = approval(page);
  await expect(dialog).toBeVisible();
  expect(await calls(page, 'computer_approval_answer')).toEqual([]);
  // Typing went through, so focus never moves to Deny on a timer; Escape still denies.
  await page.waitForTimeout(600);
  await expect(dialog.getByRole('button', { name: 'Deny' })).not.toBeFocused();
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  await expect.poll(async () => (await calls(page, 'computer_approval_answer')).map((c: any) => c.decision)).toEqual(['deny']);
});

test('typing through an opening computer approval lands in the composer and never answers it', async ({ page }) => {
  await openComputerApp(page);
  const composer = prompt(page);
  await composer.click();
  await page.keyboard.type('please fix the');
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  await page.keyboard.type(' bug and some more words', { delay: 120 });
  await expect(approval(page)).toBeVisible();
  expect(await calls(page, 'computer_approval_answer')).toEqual([]);
  expect(await composer.inputValue()).toMatch(/words$/);
});

test('a pause while typing through a computer approval never moves focus to Deny', async ({ page }) => {
  await openComputerApp(page);
  const composer = prompt(page);
  await composer.click();
  await page.keyboard.type('please fix the');
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  await page.keyboard.type(' bug');
  await page.waitForTimeout(600);
  await page.keyboard.type(' and more');
  await page.keyboard.press('Space');
  await expect(approval(page)).toBeVisible();
  expect(await calls(page, 'computer_approval_answer')).toEqual([]);
  expect(await composer.inputValue()).toBe('please fix the bug and more ');
});

test('Tab then Space while typing through a computer approval presses Deny, never Stop all', async ({ page }) => {
  await openComputerApp(page);
  const composer = prompt(page);
  await composer.click();
  await page.keyboard.type('please fix the');
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  await page.keyboard.type(' bug');
  const dialog = approval(page);
  const deny = dialog.getByRole('button', { name: 'Deny' });
  await expect(deny).toBeEnabled();
  await expect(deny).not.toBeFocused();
  await page.keyboard.press('Tab');
  await expect(deny).toBeFocused();
  await page.keyboard.press('Space');
  await expect.poll(async () => (await calls(page, 'computer_approval_answer')).map((c: any) => c.decision)).toEqual(['deny']);
  expect(await calls(page, 'computer_stop')).toEqual([]);
  expect(await composer.inputValue()).toBe('please fix the bug');
});

test('a computer approval arriving mid-composition opens only once the composition ends', async ({ page }) => {
  await openComputerApp(page);
  const composer = prompt(page);
  await composer.click();
  await composer.dispatchEvent('compositionstart');
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  await page.waitForTimeout(300);
  await expect(approval(page)).toBeHidden();
  await composer.dispatchEvent('compositionend');
  await expect(approval(page)).toBeVisible();
  expect(await calls(page, 'computer_approval_answer')).toEqual([]);
});

test('a computer approval opening over an idle composer leaves focus there for typing', async ({ page }) => {
  await openComputerApp(page);
  const composer = prompt(page);
  await composer.click();
  await page.waitForTimeout(1000);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  const dialog = approval(page);
  await expect(dialog).toBeVisible();
  await page.waitForTimeout(600);
  await expect(dialog.getByRole('button', { name: 'Deny' })).not.toBeFocused();
  await page.keyboard.type(' and more');
  await page.keyboard.press('Space');
  await expect(dialog).toBeVisible();
  expect(await calls(page, 'computer_approval_answer')).toEqual([]);
  expect(await composer.inputValue()).toMatch(/and more $/);
});

test('computer approval opening takes Enter only after the guard', async ({ page }) => {
  await openComputerApp(page);
  // Nothing editable has focus (openComputerApp blurs), so focus moves to Deny once the guard ends.
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  await page.keyboard.press('Enter');
  await page.keyboard.press('Escape');
  const dialog = approval(page);
  await expect(dialog).toBeVisible();
  expect(await calls(page, 'computer_approval_answer')).toEqual([]);
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(dialog).toBeHidden();
  await expect.poll(async () => (await calls(page, 'computer_approval_answer')).map((c: any) => c.decision)).toEqual(['deny']);
});

test('computer use mocks send done before the answer resolves and reject settled ids, like native', async ({ page }) => {
  await openComputerApp(page);
  const log = await page.evaluate(async () => {
    const { call, subscribe } = await import('/src/bridge.ts');
    const events: string[] = [];
    const stops = await Promise.all(['computer-approval-done', 'computer-handoff-done'].map(name => subscribe(name, (event: any) => events.push(`${name}:${event.id}`))));
    const approval = (window as any).__previewComputerApproval({});
    const handoff = (window as any).__previewComputerHandoff({ reason: 'Sign in' });
    const attempt = (command: string, args: Record<string, unknown>) => call(command, args).then(() => events.push(`${command}:ok`), (error: any) => events.push(`${command}:${String(error?.message ?? error)}`));
    await attempt('computer_approval_answer', { id: approval, decision: 'once' });
    await attempt('computer_approval_answer', { id: approval, decision: 'once' });
    await attempt('computer_approval_answer', { id: 'approval-unknown', decision: 'deny' });
    await attempt('computer_handoff_answer', { id: handoff, done: true });
    await attempt('computer_handoff_answer', { id: handoff, done: true });
    // A failed "always" save rejects and sends no done event.
    const always = (window as any).__previewComputerApproval({});
    (window as any).__computerFail = 'computer_approval_answer';
    await attempt('computer_approval_answer', { id: always, decision: 'always' });
    stops.forEach(stop => stop());
    return { events, approval, handoff };
  });
  expect(log.events).toEqual([
    `computer-approval-done:${log.approval}`, 'computer_approval_answer:ok',
    'computer_approval_answer:This approval request is no longer pending.',
    'computer_approval_answer:This approval request is no longer pending.',
    `computer-handoff-done:${log.handoff}`, 'computer_handoff_answer:ok',
    'computer_handoff_answer:This handoff is no longer pending.',
    'computer_approval_answer:Allowed for this task, but not remembered: Couldn’t write settings.',
  ]);
});

test('computer use mocks mirror native: act grants settle the task’s view prompt, bad decisions reject, saves announce a change', async ({ page }) => {
  await openComputerApp(page);
  const log = await page.evaluate(async () => {
    const { call, subscribe } = await import('/src/bridge.ts');
    const events: string[] = [];
    const stops = await Promise.all(['computer-approval-done', 'computer-changed'].map(name => subscribe(name, (event: any) => events.push(event?.id ? `${name}:${event.id}` : name))));
    const attempt = (command: string, args: Record<string, unknown>) => call(command, args).then(() => events.push(`${command}:ok`), (error: any) => events.push(`${command}:${String(error?.message ?? error)}`));
    const view = (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes', scope: 'view' });
    const otherTask = (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes', scope: 'view', sessionId: 'session-2' });
    const act = (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes', scope: 'act' });
    await attempt('computer_approval_answer', { id: act, decision: 'maybe' });
    await attempt('computer_approval_answer', { id: act, decision: 'session' });
    // Allow once covers nothing else.
    const view2 = (window as any).__previewComputerApproval({ app: 'Safari', bundleId: 'com.apple.Safari', scope: 'view' });
    const act2 = (window as any).__previewComputerApproval({ app: 'Safari', bundleId: 'com.apple.Safari', scope: 'act' });
    await attempt('computer_approval_answer', { id: act2, decision: 'once' });
    await attempt('computer_set_settings', { settings: { allowTerminals: true } });
    stops.forEach(stop => stop());
    return { events, view, otherTask, act, view2, act2 };
  });
  expect(log.events).toEqual([
    'computer_approval_answer:decision is once, session, always or deny',
    `computer-approval-done:${log.view}`, `computer-approval-done:${log.act}`, 'computer_approval_answer:ok',
    `computer-approval-done:${log.act2}`, 'computer_approval_answer:ok',
    'computer-changed', 'computer_set_settings:ok',
  ]);
});

test('computer approval drops the queued view prompt an act grant for the task covers', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => {
    (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes', scope: 'act' });
    (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes', scope: 'view' });
  });
  const dialog = approval(page);
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Notes' })).toBeVisible();
  await expect(dialog).toContainText('1 more waiting');
  await dialog.getByRole('button', { name: 'Allow for this task', exact: true }).click();
  // The view prompt was answered with the grant, so nothing is left to ask.
  await expect(dialog).toBeHidden();
  await expect(page.getByRole('dialog', { name: 'Claude Code wants to read Notes' })).toHaveCount(0);
  await expect.poll(async () => (await calls(page, 'computer_approval_answer')).map((c: any) => c.decision)).toEqual(['session']);
});

test('computer approval warns when PandaCode has no Accessibility access', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => { (window as any).__previewComputerStatus({ enabled: true, accessibility: false }); (window as any).__previewComputerApproval({ app: 'Notes' }); });
  const dialog = approval(page);
  const warning = dialog.locator('.computer-approval-access');
  await expect(warning.locator('span:not(.computer-permission-icon)').first()).toHaveText('PandaCode doesn’t have Accessibility access yet, so Allow is off until you grant it in System Settings.');
  // Allow can't work without access: every allow is off, Deny is not.
  for (const name of ['Always allow', 'Allow once', 'Allow for this task']) await expect(dialog.getByRole('button', { name })).toBeDisabled();
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeEnabled();
  // The tone sits on the leading icon, never on a data-tone.
  await expect(warning.locator('[data-state-tone="near"]')).toHaveCount(1);
  await expect(warning.locator('[data-tone]')).toHaveCount(0);
  // The warning is part of the prompt's description while it shows.
  await expect(dialog).toHaveAttribute('aria-describedby', /\bcomputer-approval-access\b/);
  // Granted in System Settings while the prompt is up: native says nothing, so coming back to the window re-reads it.
  await page.evaluate(() => (window as any).__previewComputerStatus({ accessibility: true }, { silent: true }));
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await expect(warning).toBeHidden();
  await expect(dialog.getByRole('button', { name: 'Allow for this task' })).toBeEnabled();
  await expect(dialog).not.toHaveAttribute('aria-describedby', /computer-approval-access/);
  await dialog.getByRole('button', { name: 'Deny' }).click();
  await expect(dialog).toBeHidden();
  // With access, a new prompt never shows it.
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Safari' }));
  await expect(approval(page).getByRole('heading', { name: 'Claude Code wants to use Safari' })).toBeVisible();
  await expect(approval(page).locator('.computer-approval-access')).toBeHidden();
});

test('Open System Settings in the approval prompt opens Accessibility without answering or granting', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => { (window as any).__previewComputerStatus({ enabled: true, accessibility: false }); (window as any).__previewComputerApproval({ app: 'Notes' }); });
  const dialog = approval(page);
  const open = dialog.getByRole('button', { name: 'Open System Settings' });
  await expect(open).toBeEnabled();
  await page.evaluate(() => { (window as any).__computerCalls = []; });
  await open.click();
  await expect.poll(() => calls(page, 'computer_request_permission')).toEqual([{ kind: 'accessibility' }]);
  expect(await calls(page, 'computer_approval_answer')).toEqual([]);
  await expect(dialog).toBeVisible();
  // Like native, opening System Settings grants nothing: the warning stays.
  await expect(dialog.locator('.computer-approval-access')).toBeVisible();
});

test('computer approval allowed near its deadline closes without saying it timed out', async ({ page }) => {
  await openComputerApp(page);
  await watchTimedOut(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ expiresAt: Date.now() + 1400 }));
  const dialog = approval(page);
  await dialog.getByRole('button', { name: 'Allow once', exact: true }).click();
  await expect(dialog).toBeHidden();
  expect(await sawTimedOut(page)).toBe(false);
  await expect.poll(async () => (await calls(page, 'computer_approval_answer')).map((c: any) => c.decision)).toEqual(['once']);
});

test('computer approval shows the Always allow hint in the app tooltip, not a native title', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({}));
  const always = approval(page).getByRole('button', { name: 'Always allow' });
  await expect(always).toBeEnabled();
  await expect(always).not.toHaveAttribute('title', /./);
  await expect(always).toHaveAccessibleDescription('In every task. Still asks when you’re away.');
  await always.hover();
  await expect(page.getByRole('tooltip')).toHaveText('In every task. Still asks when you’re away.');
});

test('the approval title wraps a long app name to two lines instead of cutting it off', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'A Very Long Application Name That Keeps Going Past The Edge Of The Dialog', bundleId: 'com.example.long' }));
  const title = approval(page).locator('#computer-approval-title');
  await expect(title).toBeVisible();
  const box = await title.evaluate(element => { const style = getComputedStyle(element); return { whiteSpace: style.whiteSpace, lines: Math.round(element.getBoundingClientRect().height / parseFloat(style.lineHeight)) }; });
  expect(box.whiteSpace).toBe('normal');
  expect(box.lines).toBe(2);
});

test('after a stop the approval says why an always-allowed app asks again, beside the capability line', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes' }));
  const dialog = approval(page);
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Notes' })).toBeVisible();
  await expect(dialog).not.toContainText(PAUSED);
  await expect(dialog).toHaveAccessibleDescription(/^It can read windows in Notes and click/);
  await page.evaluate(() => (window as any).__previewComputerStop());
  await expect(dialog).toHaveCount(0);
  const events = await page.evaluate(async () => {
    const { subscribe } = await import('/src/bridge.ts');
    const seen: unknown[] = [];
    const stop = await subscribe('computer-approval' as any, (event: unknown) => seen.push(event));
    (window as any).__previewComputerApproval({ app: 'TextEdit' });
    stop();
    return seen as { afterStop?: boolean }[];
  });
  expect(events.map(event => event.afterStop)).toEqual([true]);
  await expect(dialog.locator('.computer-approval-paused')).toHaveText(PAUSED);
  // Always allow says what it does now: saved, used once computer use is back on.
  const always = dialog.getByRole('button', { name: 'Always allow' });
  await expect(always).toHaveAttribute('aria-description', /takes effect after you turn computer use off and on/);
  await expect(always).toHaveAttribute('data-tip', /takes effect after you turn computer use off and on/);
  await expect(dialog).toHaveAccessibleDescription(`It can read windows in TextEdit and click, type and scroll in them, without moving your pointer. ${PAUSED} App ID: com.apple.TextEdit`);
});

test('Stop all computer actions in an open approval reaches computer_stop while a batch runs', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
  await expect(page.getByRole('group', { name: 'Computer use' })).toBeVisible();
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  const dialog = approval(page);
  // Deny stays the default; Stop is in the modal, so keyboard users reach it.
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeFocused();
  const stop = dialog.getByRole('button', { name: 'Stop all computer actions' });
  // Stop sits after the decisions: Deny, Allow once, Allow for this task, then Stop.
  for (let i = 0; i < 3; i++) await page.keyboard.press('Tab');
  await expect(stop).toBeFocused();
  await page.evaluate(() => { (window as any).__computerCalls = []; });
  await page.keyboard.press('Enter');
  await expect.poll(() => calls(page, 'computer_stop')).toEqual([{}]);
  await expect(dialog).toBeHidden();
  await expect(page.getByRole('group', { name: 'Computer use' })).toBeHidden();
  expect(await calls(page, 'computer_approval_answer')).toEqual([]);
});

test('a failed Stop all in the approval says so and leaves the request and Stop usable', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  const dialog = approval(page);
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeFocused();
  await page.evaluate(() => { (window as any).__computerFail = 'computer_stop'; });
  const stop = dialog.getByRole('button', { name: 'Stop all computer actions' });
  await stop.click();
  await expect(dialog.getByRole('alert')).toContainText('Couldn’t stop computer actions: ');
  await expect(stop).toBeEnabled();
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeEnabled();
});

test('Escape mid-composition never denies the approval', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  const dialog = approval(page);
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeFocused();
  for (const init of [{ isComposing: true }, { keyCode: 229 }]) await dialog.getByRole('button', { name: 'Deny' }).dispatchEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true, ...init });
  await page.waitForTimeout(300);
  await expect(dialog).toBeVisible();
  expect(await calls(page, 'computer_approval_answer')).toEqual([]);
});

test('the approval prompt shows the agent’s stated purpose as its words, escaped', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes', purpose: 'Save <b>x</b> to Notes' }));
  const dialog = approval(page);
  const purpose = dialog.locator('.computer-approval-purpose');
  await expect(purpose).toHaveText('Its stated reason: Save <b>x</b> to Notes');
  await expect(purpose).not.toHaveAttribute('data-tip', /./);
  await expect(purpose.locator('b')).toHaveCount(0);
  await expect(dialog).toHaveAccessibleDescription(/^Its stated reason: .?Save <b>x<\/b> to Notes.? It can read windows in Notes/);
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  // No purpose: nothing is shown or described.
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Safari' }));
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Safari' })).toBeVisible();
  await expect(dialog.locator('.computer-approval-purpose')).toHaveCount(0);
  await expect(dialog).toHaveAccessibleDescription(/^It can read windows in Safari/);
});

test('a long purpose is cut with an ellipsis and shown whole in its tooltip', async ({ page }) => {
  await openComputerApp(page);
  const long = `Open the quarterly report and copy ${'every total '.repeat(15)}into the summary`;
  await page.evaluate(purpose => (window as any).__previewComputerApproval({ app: 'Notes', purpose }), long);
  const purpose = approval(page).locator('.computer-approval-purpose');
  await expect(purpose).toHaveAttribute('data-tip', long);
  const shown = (await purpose.locator('q').textContent())!;
  expect(shown.endsWith('…')).toBe(true);
  expect([...shown].length).toBeLessThanOrEqual(120);
  expect(long.startsWith(shown.slice(0, -1))).toBe(true);
});

test('the prompt names the app a grant goes to by its bundle id, under the title', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Safari', bundleId: 'com.apple.Safari', purpose: 'Read the page' }));
  const dialog = approval(page);
  const bundle = dialog.locator('.computer-approval-bundle');
  await expect(bundle).toHaveText('App ID: com.apple.Safari');
  await expect(bundle).toHaveCSS('color', await dialog.locator('.computer-countdown').evaluate(el => getComputedStyle(el).color));
  // The detail line no longer repeats it.
  await expect(dialog.locator('#computer-approval-detail')).not.toContainText('com.apple.Safari');
  await expect(dialog).toHaveAccessibleDescription(/App ID: com\.apple\.Safari$/);
  // The task line sits straight under the title, before the bundle id and the stated reason.
  expect(await dialog.evaluate(el => [...el.querySelectorAll('.dialog-heading, #computer-approval-detail, .computer-approval-bundle, .computer-approval-purpose')].map(node => node.id || node.className)))
    .toEqual(['dialog-heading', 'computer-approval-detail', 'computer-approval-bundle', 'computer-approval-purpose']);
});

test('Stop all in the approval explains what it costs', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  const stop = approval(page).getByRole('button', { name: 'Stop all computer actions' });
  await expect(stop).toHaveAccessibleDescription(/^Stops every agent’s computer actions now\. Apps you set to Always allow will ask again/);
  await expect(stop).toHaveAttribute('data-tip', /^Stops every agent’s computer actions now/);
  await expect(stop).not.toHaveAttribute('title', /./);
});

test('computer approval pending across a reload shows again from computer_status', async ({ page }) => {
  await openComputerApp(page);
  const request = { id: 'a1', app: 'Safari', bundleId: 'com.apple.Safari' };
  await page.evaluate(event => (window as any).__previewComputerApproval(event), request);
  const dialog = approval(page);
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Safari' })).toBeVisible();
  // Native still holds it after the reload; its event went out before the window listened.
  await page.addInitScript(seed => { (window as any).__previewComputerPendingSeed = [seed]; }, { kind: 'approval', ...request });
  await page.reload();
  await expect(dialog.getByRole('heading', { name: 'Claude Code wants to use Safari' })).toBeVisible({ timeout: 20_000 });
  await dialog.getByRole('button', { name: 'Allow once', exact: true }).click();
  await expect(dialog).toBeHidden();
  await expect.poll(() => calls(page, 'computer_approval_answer')).toEqual([{ id: 'a1', decision: 'once' }]);
});

test('a non-modal computer handoff card leaves the native composer shown; a modal dialog still hides it', async ({ page }) => {
  await openComputerApp(page);
  const owned = await page.evaluate(async () => {
    const { pageHost } = await import('/src/native-composer-style.ts' as string);
    const host = pageHost(() => {}, async () => true, () => {}, { sessionId: '', drafts: new Map() }, { ownsThread: () => false }, new Set(), () => {});
    const handoff = Object.assign(document.createElement('dialog'), { className: 'computer-handoff' });
    const modal = document.createElement('dialog');
    document.body.append(handoff, modal);
    handoff.show();
    const withHandoff = host.ownedElsewhere();
    modal.showModal();
    const withModal = host.ownedElsewhere();
    handoff.remove(); modal.remove();
    return [withHandoff, withModal];
  });
  expect(owned).toEqual([false, true]);
});

test('a tall approval scrolls inside its glass: the dialog stays put and the glass covers it after a scroll', async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 220 });
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes' }));
  const dialog = approval(page);
  await expect(dialog.getByRole('button', { name: 'Deny', exact: true })).toBeAttached();
  const layout = await dialog.evaluate(node => {
    const body = node.querySelector<HTMLElement>('.computer-approval-body')!;
    body.scrollTop = body.scrollHeight;
    const glass = node.querySelector('.computer-approval-glass')!.getBoundingClientRect(), plate = node.getBoundingClientRect();
    return { scrolls: body.scrollHeight > body.clientHeight, scrolled: body.scrollTop > 0, dialogScroll: node.scrollTop,
      // The glass fills the padding box: within the dialog's 1px transparent border.
      covers: Math.max(Math.abs(glass.top - plate.top), Math.abs(glass.bottom - plate.bottom)) <= 1 };
  });
  expect(layout).toEqual({ scrolls: true, scrolled: true, dialogScroll: 0, covers: true });
  await expect(dialog.getByRole('button', { name: 'Deny', exact: true })).toBeInViewport();
});

test('with computer use off at launch, the prompts load on the first approval event and show it', async ({ page }) => {
  let uiRequested = false;
  page.on('request', request => { if (request.url().includes('/src/computer-ui.ts')) uiRequested = true; });
  await openApp(page);
  await computerUiArmed(page);
  // Off and nothing open: only the launch status read ran, and the prompts' chunk was never asked for.
  await expect.poll(() => calls(page, 'computer_status').then(list => list.length)).toBe(1);
  expect(uiRequested).toBe(false);
  await expect(page.locator('dialog.computer-approval')).toHaveCount(0);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes' }));
  await expect(approval(page).getByRole('heading', { name: 'Claude Code wants to use Notes' })).toBeVisible();
  expect(uiRequested).toBe(true);
  await expect(approval(page).getByRole('button', { name: 'Deny' })).toBeVisible();
  await expect(page.locator('dialog.computer-approval')).toHaveCount(1);
});

test('agent-written names and reasons are bidi-isolated in the approval prompt', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'ملاحظات', agent: 'Codex', purpose: 'احفظ الملاحظة' }));
  const dialog = page.getByRole('dialog', { name: 'Codex wants to use ملاحظات' });
  await expect(dialog.locator('#computer-approval-title bdi')).toHaveText(['Codex', 'ملاحظات']);
  await expect(dialog.locator('.computer-approval-purpose q')).toHaveAttribute('dir', 'auto');
});

test('the approval detail line isolates an RTL task title', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => [
    (window as any).__previewComputerApproval({ app: 'Notes', taskTitle: 'כתוב את ההערות' }),
    (window as any).__previewComputerApproval({ app: 'Safari' }),
  ]);
  await expect(approval(page).locator('#computer-approval-detail')).toHaveText('\u2068כתוב את ההערות\u2069 · 1 more waiting');
});
