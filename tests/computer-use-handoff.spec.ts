import { expect, test } from '@playwright/test';
import { prompt, settings, calls, approval, openComputerApp, handoff, overlaps, watchTimedOut, sawTimedOut, held } from './computer-use-helpers';

for (const [label, done] of [['Done — hand back', true], ['Can’t do it', false]] as const) {
  test(`computer handoff answers done:${done}`, async ({ page }) => {
    await openComputerApp(page);
    const id = await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: '<b>Sign in</b> to your bank', taskTitle: 'Pay the bill' }));
    const panel = handoff(page);
    await expect(panel).toContainText('<b>Sign in</b> to your bank');
    await expect(panel.locator('b')).toHaveCount(0);
    await expect(panel).toContainText('\u2068Pay the bill\u2069 · \u2068Safari\u2069');
    // Non-modal: the composer stays usable.
    await prompt(page).fill('still here');
    await expect(prompt(page)).toHaveValue('still here');
    const button = panel.getByRole('button', { name: label, exact: true });
    // "Can’t do it" ends the wait, so it says what it tells the agent.
    if (!done) {
      await expect(button).toHaveAttribute('data-tip', 'Tells the agent you couldn’t finish this step.');
      await expect(button).toHaveAttribute('aria-description', 'Tells the agent you couldn’t finish this step.');
    }
    await button.click();
    await expect(panel).toBeHidden();
    await expect.poll(() => calls(page, 'computer_handoff_answer')).toEqual([{ id, done }]);
  });
}

test('computer handoff queues and closes when native settles it', async ({ page }) => {
  await openComputerApp(page);
  const [first, second] = await page.evaluate(() => [
    (window as any).__previewComputerHandoff({ reason: 'Sign in' }),
    (window as any).__previewComputerHandoff({ reason: 'Solve the CAPTCHA', app: 'Chrome' }),
  ]);
  const panel = handoff(page);
  await expect(panel).toContainText('1 more waiting');
  await expect(page.locator('.computer-handoff-live')).toHaveText('1 more waiting');
  await page.keyboard.press('Escape');
  await expect(panel).toContainText('Sign in');
  await page.evaluate(id => (window as any).__previewComputerHandoffDone(id), first);
  await expect(panel).toContainText('Solve the CAPTCHA');
  await expect(panel).not.toContainText('more waiting');
  await page.evaluate(id => (window as any).__previewComputerHandoffDone(id), second);
  await expect(panel).toBeHidden();
  expect(await calls(page, 'computer_handoff_answer')).toEqual([]);
});

test('computer handoff leaves focus in the composer and keeps clear of the send button', async ({ page }) => {
  await openComputerApp(page);
  const composer = prompt(page);
  await composer.click();
  await page.keyboard.type('half a ');
  await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: 'Sign in' }));
  const panel = handoff(page);
  await expect(panel).toBeVisible();
  await expect(composer).toBeFocused();
  await page.keyboard.type('sentence ok');
  await expect(composer).toHaveValue('half a sentence ok');
  expect(await calls(page, 'computer_handoff_answer')).toEqual([]);
  await expect(page.locator('.computer-handoff-live')).toHaveText('Claude Code needs you: Sign in. Press F6 to answer.');
  const box = (await panel.boundingBox())!, send = (await page.getByRole('button', { name: 'Send message' }).boundingBox())!;
  const overlaps = box.x < send.x + send.width && send.x < box.x + box.width && box.y < send.y + send.height && send.y < box.y + box.height;
  expect(overlaps).toBe(false);
});

test('computer handoff names the agent, counts down and times out', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerHandoff({ agent: 'Codex', reason: 'Sign in', expiresAt: Date.now() + 5 * 60_000 }));
  const panel = page.getByRole('dialog', { name: 'Codex needs you' });
  await expect(panel.locator('.computer-countdown-clock')).toHaveText(/^[45]:\d\d left$/);
  await expect(panel.locator('.computer-countdown-text')).toHaveText('About 4 minutes left to answer.');
  await page.evaluate(() => (window as any).__previewComputerHandoffDone('handoff-1'));
  await expect(panel).toBeHidden();
  await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: 'Solve it', expiresAt: Date.now() + 1500 }));
  await expect(handoff(page).getByRole('alert')).toHaveText('Timed out. The agent was told it can ask again.');
  await expect(handoff(page)).toBeHidden();
  expect(await calls(page, 'computer_handoff_answer')).toEqual([]);
});

test('computer handoff keeps the panel open when an answer fails, and a retry sends it', async ({ page }) => {
  await openComputerApp(page);
  const id = await page.evaluate(() => { (window as any).__computerFail = 'computer_handoff_answer'; return (window as any).__previewComputerHandoff({ reason: 'Sign in' }); });
  const panel = handoff(page);
  const done = panel.getByRole('button', { name: 'Done — hand back' });
  await done.click();
  await expect(panel.getByRole('alert')).toHaveText('Computer use isn’t responding.');
  await expect(panel).toBeVisible();
  await expect(done).toBeFocused();
  await done.click();
  await expect(panel).toBeHidden();
  await expect.poll(() => calls(page, 'computer_handoff_answer')).toEqual([{ id, done: true }, { id, done: true }]);
});

for (const width of [1280, 1440]) {
  test(`computer handoff stays clear of Settings and the composer at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 860 });
    await openComputerApp(page);
    await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: 'Sign in to your bank, then hand back.' }));
    const panel = handoff(page);
    await expect(panel.getByRole('button', { name: 'Done — hand back' })).toBeVisible();
    const send = (await page.getByRole('button', { name: 'Send message' }).boundingBox())!;
    const composer = (await page.locator('#composer-area').boundingBox())!;
    const box = (await panel.boundingBox())!;
    expect(overlaps(box, send)).toBe(false);
    expect(box.y + box.height).toBeLessThanOrEqual(composer.y);

    // Settings: only the chip shows, and the switch under it still takes the click.
    await page.keyboard.press('Meta+,');
    await settings(page).getByRole('tab', { name: 'Tools', exact: true }).click();
    await settings(page).getByRole('tab', { name: 'Computer use', exact: true }).click();
    const tab = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
    const enable = tab.getByRole('switch', { name: 'Enable computer use' });
    const chip = panel.getByRole('button', { name: /needs you\. Show the request$/ });
    await expect(chip).toBeVisible();
    await expect(chip).toContainText(/\d:\d\d/);
    await expect(panel.getByRole('button', { name: 'Done — hand back' })).toBeHidden();
    for (const control of [enable, tab.getByRole('button', { name: 'Grant Screen Recording' })]) {
      const hit = await control.evaluate(element => { const r = element.getBoundingClientRect(); return document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2) === element; });
      expect(hit).toBe(true);
    }
    expect(overlaps((await panel.boundingBox())!, (await settings(page).locator('.settings-content').boundingBox())!)).toBe(false);
    await enable.click();
    await expect(enable).toBeChecked();
    // The chip opens on request; closing Settings brings back the docked panel.
    await chip.click();
    await expect(panel.getByRole('button', { name: 'Done — hand back' })).toBeFocused();
    await page.getByRole('button', { name: 'Back to the workspace' }).click();
    await expect(panel.getByRole('button', { name: 'Done — hand back' })).toBeVisible();
  });
}

test('computer handoff collapses to a chip and expands again', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerHandoff({ agent: 'Codex', reason: 'Sign in' }));
  const panel = page.getByRole('dialog', { name: 'Codex needs you' });
  await panel.getByRole('button', { name: 'Collapse' }).click();
  const chip = panel.getByRole('button', { name: 'Codex needs you. Show' });
  await expect(chip).toBeFocused();
  await expect(chip).toContainText(/Codex needs you4:\d\d|Codex needs you\s*4:\d\d/);
  await expect(panel.locator('#computer-handoff-reason')).toBeHidden();
  expect((await panel.boundingBox())!.height).toBeLessThan(48);
  await page.keyboard.press('Enter');
  await expect(panel.getByRole('button', { name: 'Done — hand back' })).toBeFocused();
  await expect(panel).toContainText('Sign in');
});

test('computer handoff answered from the keyboard gives focus back to the composer', async ({ page }) => {
  await openComputerApp(page);
  const composer = prompt(page);
  await composer.click();
  await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: 'Sign in' }));
  const panel = handoff(page);
  await expect(panel).toBeVisible();
  await expect(composer).toBeFocused();
  // F6 reaches the panel and leaves it again.
  await page.keyboard.press('F6');
  const done = panel.getByRole('button', { name: 'Done — hand back' });
  await expect(done).toBeFocused();
  await page.keyboard.press('F6');
  await expect(composer).toBeFocused();
  await page.keyboard.press('F6');
  await expect(done).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(panel).toBeHidden();
  await expect(composer).toBeFocused();
});

test('computer handoff keeps focus in the panel when the next request replaces the answered one', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => { (window as any).__previewComputerHandoff({ reason: 'Sign in' }); (window as any).__previewComputerHandoff({ reason: 'Solve the CAPTCHA' }); });
  const panel = handoff(page);
  await page.keyboard.press('F6');
  await page.keyboard.press('Enter');
  await expect(panel).toContainText('Solve the CAPTCHA');
  await expect(panel.getByRole('button', { name: 'Can’t do it' })).toBeFocused();
});

test('computer handoff scrolls a tall request inside its glass', async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 520 });
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: Array.from({ length: 40 }, (_, i) => `Step ${i + 1}: do the thing.`).join('\n') }));
  const panel = handoff(page);
  const body = panel.locator('.computer-handoff-body');
  await expect(panel.getByRole('button', { name: 'Done — hand back' })).toBeAttached();
  expect(await body.evaluate(element => element.scrollHeight > element.clientHeight)).toBe(true);
  await body.evaluate(element => { element.scrollTop = element.scrollHeight; });
  expect(await body.evaluate(element => element.scrollTop)).toBeGreaterThan(0);
  // The dialog itself never scrolls, so the glass behind the content covers it all the way down.
  expect(await panel.evaluate(element => [getComputedStyle(element).overflowY, element.scrollTop])).toEqual(['hidden', 0]);
  const glass = (await panel.locator('.computer-handoff-glass').boundingBox())!, box = (await panel.boundingBox())!;
  expect(Math.abs(glass.y - box.y)).toBeLessThanOrEqual(1);
  // Inside the dialog's 1px (transparent) border.
  expect(Math.abs(glass.height - box.height)).toBeLessThanOrEqual(2);
  expect(await panel.locator('.computer-handoff-glass').evaluate(element => getComputedStyle(element).backgroundColor)).not.toBe('rgba(0, 0, 0, 0)');
  await expect(panel.getByRole('button', { name: 'Done — hand back' })).toBeInViewport();
});

test('in a narrow pane a tall computer handoff panel stops clear of the action dock', async ({ page }) => {
  // Just above the 650 px breakpoint the dock still floats at the pane's right edge, within the panel's width.
  await page.setViewportSize({ width: 660, height: 800 });
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: Array.from({ length: 40 }, (_, i) => `Step ${i + 1}: do the thing in the app, then go on to the next step.`).join('\n') }));
  const panel = handoff(page);
  await expect(panel.getByRole('button', { name: 'Done — hand back' })).toBeVisible();
  const dock = (await page.locator('#action-dock').boundingBox())!;
  expect(dock.width).toBeGreaterThan(0);
  await expect.poll(async () => overlaps((await panel.boundingBox())!, dock)).toBe(false);
  const hit = await page.evaluate(() => { const r = document.querySelector('#action-dock')!.getBoundingClientRect(); return !!document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2)?.closest('#action-dock'); });
  expect(hit).toBe(true);
});

test('computer handoff answered near its deadline closes without saying it timed out', async ({ page }) => {
  await openComputerApp(page);
  await watchTimedOut(page);
  await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: 'Sign in', expiresAt: Date.now() + 1000 }));
  const panel = handoff(page);
  await panel.getByRole('button', { name: 'Done — hand back' }).click();
  await expect(panel).toBeHidden();
  expect(await sawTimedOut(page)).toBe(false);
});

test('answering an approval or handoff native already settled closes it quietly', async ({ page }) => {
  await openComputerApp(page);
  // Native settled each one, but the UI missed the done event.
  await page.evaluate(() => {
    (window as any).__previewComputerApprovalDone((window as any).__previewComputerApproval({}), { missed: true });
    (window as any).__previewComputerHandoffDone((window as any).__previewComputerHandoff({ reason: 'Sign in' }), { missed: true });
  });
  const dialog = approval(page);
  await dialog.getByRole('button', { name: 'Allow for this task', exact: true }).click();
  await expect(dialog).toBeHidden();
  const panel = handoff(page);
  await panel.getByRole('button', { name: 'Done — hand back' }).click();
  await expect(panel).toBeHidden();
  await expect(page.getByRole('alert').filter({ hasText: /pending|Timed out|couldn’t/ })).toHaveCount(0);
});

test('computer handoff guards the next request after Done, so a held Enter cannot answer it', async ({ page }) => {
  await openComputerApp(page);
  const [first] = await page.evaluate(() => [(window as any).__previewComputerHandoff({ reason: 'Sign in' }), (window as any).__previewComputerHandoff({ reason: 'Solve the CAPTCHA' })]);
  const panel = handoff(page);
  await page.keyboard.press('F6');
  await expect(panel.getByRole('button', { name: 'Done — hand back' })).toBeFocused();
  await page.keyboard.press('Enter');
  await page.keyboard.press('Enter');
  await expect(panel).toContainText('Solve the CAPTCHA');
  await expect(panel.getByRole('button', { name: 'Done — hand back' })).toBeDisabled();
  await panel.getByRole('button', { name: 'Done — hand back' }).click({ force: true });
  await expect(panel.getByRole('button', { name: 'Can’t do it' })).toBeFocused();
  await expect.poll(() => calls(page, 'computer_handoff_answer')).toEqual([{ id: first, done: true }]);
});

test('computer handoff guards the next request after a mouse answer too (a double-click cannot answer it)', async ({ page }) => {
  await openComputerApp(page);
  const [first] = await page.evaluate(() => [(window as any).__previewComputerHandoff({ reason: 'Sign in' }), (window as any).__previewComputerHandoff({ reason: 'Solve the CAPTCHA' })]);
  const panel = handoff(page);
  // WKWebView leaves focus where it was on a click: start from the composer, outside the panel.
  await page.locator('#prompt').focus();
  await panel.getByRole('button', { name: 'Done — hand back' }).dispatchEvent('click');
  await expect(panel).toContainText('Solve the CAPTCHA');
  await expect(panel.getByRole('button', { name: 'Done — hand back' })).toBeDisabled();
  await expect.poll(() => calls(page, 'computer_handoff_answer')).toEqual([{ id: first, done: true }]);
});

test('computer handoff leaves F6 alone while a modal approval covers it', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => { (window as any).__previewComputerHandoff({ reason: 'Sign in' }); (window as any).__previewComputerApproval({ app: 'Notes' }); });
  const dialog = approval(page);
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeFocused();
  await page.evaluate(() => window.addEventListener('keydown', event => { if (event.key === 'F6') (window as any).__f6Prevented = event.defaultPrevented; }));
  await page.keyboard.press('F6');
  expect(await page.evaluate(() => (window as any).__f6Prevented)).toBe(false);
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeFocused();
});

test('the handoff announcement leaves out F6 while a toast with buttons owns it', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => {
    const toast = document.querySelector<HTMLElement>('#toast')!;
    toast.innerHTML = '<span>Saved</span><button type="button">Undo</button>';
    toast.hidden = false;
  });
  await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: 'Sign in' }));
  await expect(handoff(page)).toBeVisible();
  await expect(page.locator('.computer-handoff-live')).toHaveText('Claude Code needs you: Sign in.');
});

test('a collapsed handoff that times out is announced', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerHandoff({ agent: 'Codex', reason: 'Sign in', expiresAt: Date.now() + 2500 }));
  const panel = page.getByRole('dialog', { name: 'Codex needs you' });
  await panel.getByRole('button', { name: 'Collapse' }).click();
  await expect(panel.getByRole('button', { name: 'Codex needs you. Show' })).toBeFocused();
  await expect(page.locator('.computer-handoff-live')).toHaveText('Codex’s request timed out. The agent was told it can ask again.');
  await expect(panel.locator('.computer-handoff-chip')).toHaveAttribute('aria-label', 'Codex’s request timed out');
  await expect(panel).toBeHidden();
});

test('the handoff announcement never doubles a reason’s own full stop', async ({ page }) => {
  await openComputerApp(page);
  const live = page.locator('.computer-handoff-live');
  for (const [reason, said] of [['Sign in.', 'Sign in.'], ['Solve the CAPTCHA!', 'Solve the CAPTCHA!'], ['Approve the login?', 'Approve the login?'], ['Sign in', 'Sign in.']]) {
    const id = await page.evaluate(r => (window as any).__previewComputerHandoff({ reason: r }), reason);
    await expect(live).toHaveText(`Claude Code needs you: ${said} Press F6 to answer.`);
    await page.evaluate(done => (window as any).__previewComputerHandoffDone(done), id);
    await expect(handoff(page)).toBeHidden();
  }
});

test('F6 mid-composition leaves the handoff alone', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: 'Sign in' }));
  await expect(handoff(page)).toBeVisible();
  await prompt(page).focus();
  for (const init of [{ isComposing: true }, { keyCode: 229 }]) {
    const prevented = await prompt(page).evaluate((element, extra) => {
      const event = new KeyboardEvent('keydown', { key: 'F6', bubbles: true, cancelable: true, isComposing: !!extra.isComposing });
      if (extra.keyCode) Object.defineProperty(event, 'keyCode', { get: () => extra.keyCode });
      element.dispatchEvent(event);
      return event.defaultPrevented;
    }, init as { isComposing?: boolean; keyCode?: number });
    expect(prevented).toBe(false);
    await expect(prompt(page)).toBeFocused();
  }
});

test('computer handoff pending across a reload shows again from computer_status', async ({ page }) => {
  await openComputerApp(page);
  const request = { id: 'h1', app: 'Safari', reason: 'Sign in to your bank' };
  await page.evaluate(event => (window as any).__previewComputerHandoff(event), request);
  const panel = handoff(page);
  await expect(panel).toContainText('Sign in to your bank');
  // Native still holds it after the reload; its event went out before the window listened.
  await page.addInitScript(seed => { (window as any).__previewComputerPendingSeed = [seed]; }, { kind: 'handoff', ...request });
  await page.reload();
  await expect(panel).toContainText('Sign in to your bank', { timeout: 20_000 });
  await panel.getByRole('button', { name: 'Done — hand back' }).click();
  await expect(panel).toBeHidden();
  await expect.poll(() => calls(page, 'computer_handoff_answer')).toEqual([{ id: 'h1', done: true }]);
});

test('an approval and a handoff asked before computer use UI loads still show once it does', async ({ page }) => {
  // Computer use's UI loads after the first paint; native lists what is pending in computer_status, which the installers replay.
  let release!: () => void;
  const held = new Promise<void>(resolve => { release = resolve; });
  await page.route('**/src/computer-ui.ts*', async route => { await held; await route.continue(); });
  await page.goto('/');
  await expect(prompt(page)).toBeEnabled({ timeout: 20_000 });
  await page.evaluate(() => { (window as any).__previewComputerApproval({ app: 'Notes' }); (window as any).__previewComputerHandoff({ reason: 'Sign in' }); });
  await expect(page.locator('.computer-busy-live')).toHaveCount(0);
  release();
  await expect(approval(page)).toBeVisible();
  await approval(page).getByRole('button', { name: 'Deny' }).click();
  await expect(handoff(page)).toContainText('Sign in');
});

for (const surface of ['handoff', 'busy'] as const) {
  test(`composer popovers paint above the ${surface === 'handoff' ? 'handoff panel' : 'busy chip'}`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 940 });
    await openComputerApp(page);
    if (surface === 'handoff') {
      await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: 'Sign in' }));
      await expect(handoff(page)).toBeVisible();
    } else {
      await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: true }));
      await expect(page.getByRole('group', { name: 'Computer use' })).toBeVisible();
    }
    // Centre and bottom-left row of a menu: the topmost element there is the menu itself.
    const owns = (selector: string) => page.evaluate(sel => {
      const menu = document.querySelector(sel)!, box = menu.getBoundingClientRect();
      return [[box.left + box.width / 2, box.top + box.height / 2], [box.left + 12, box.bottom - 12]]
        .map(([x, y]) => menu.contains(document.elementFromPoint(x, y)));
    }, selector);
    await prompt(page).focus();
    await page.keyboard.type('@');
    await expect(page.locator('.file-mention-menu:not([aria-hidden="true"])')).toBeVisible();
    expect(await owns('.file-mention-menu:not([aria-hidden="true"])')).toEqual([true, true]);
    await page.keyboard.press('Escape');
    await prompt(page).fill('');
    await page.locator('#model-picker-trigger').click();
    const picker = page.getByRole('dialog', { name: 'Harness and model', exact: true });
    await expect(picker).toBeVisible();
    await picker.evaluate(el => el.setAttribute('data-hit-probe', ''));
    expect(await owns('[data-hit-probe]')).toEqual([true, true]);
  });
}
