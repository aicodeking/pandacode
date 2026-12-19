import { expect, test, type Page } from '@playwright/test';
import { prompt, settings, calls, approval, openApp, openComputerApp, openComputerSettings, handoff, PAUSED } from './computer-use-helpers';

test('computer use settings render, save and grant', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const enable = panel.getByRole('switch', { name: 'Enable computer use' });
  await expect(enable).not.toBeChecked();
  await expect(panel.getByRole('img', { name: 'About Computer use' })).toHaveAttribute('aria-description', 'Agents can read and act in Mac apps in the background. The pointer never moves; ⌃⌥⌘⎋ stops them.');
  await expect(panel).not.toContainText('Ctrl+Opt+Cmd+Esc');
  await expect(panel.locator('[data-permission="accessibility"] [data-state-tone="ready"]')).toBeVisible();
  await expect(panel.locator('[data-permission="screenRecording"] [data-state-tone="near"]')).toBeVisible();

  await enable.click();
  await expect(enable).toBeChecked();
  await expect.poll(() => calls(page, 'computer_set_settings')).toEqual([{ settings: { enabled: true } }]);
  await expect(enable).toBeFocused();

  await panel.getByRole('switch', { name: 'Allow terminal apps' }).click();
  await expect(panel.getByRole('switch', { name: 'Allow terminal apps' })).toBeChecked();
  await expect.poll(async () => (await calls(page, 'computer_set_settings')).at(-1)).toEqual({ settings: { allowTerminals: true } });

  const screenshots = panel.getByRole('switch', { name: 'Allow screenshots' });
  await expect(screenshots).toBeChecked();
  await screenshots.click();
  await expect(screenshots).not.toBeChecked();
  await expect.poll(async () => (await calls(page, 'computer_set_settings')).at(-1)).toEqual({ settings: { allowScreenshots: false } });
  await expect(panel.locator('.computer-hotkey')).toContainText('Press ⌃⌥⌘⎋');
  await expect(panel.locator('[data-permission="screenRecording"]')).toContainText('relaunch');

  // Real switches, not the 16px checkbox the generic setting-row rule draws.
  expect((await enable.boundingBox())!.width).toBeGreaterThan(30);
  // The relaunch hint wraps rather than being cut off.
  expect(await panel.locator('[data-permission="screenRecording"] small').evaluate(element => element.scrollWidth <= element.clientWidth + 1)).toBe(true);

  await panel.getByRole('button', { name: 'Grant Screen Recording' }).click();
  await expect.poll(() => calls(page, 'computer_request_permission')).toEqual([{ kind: 'screenRecording' }]);
  // Like native, the request only opens System Settings; the grant there is silent, so coming back re-reads it.
  await expect(panel.locator('[data-permission="screenRecording"] [data-state-tone="near"]')).toBeVisible();
  await page.evaluate(() => (window as any).__previewComputerStatus({ screenRecording: true }, { silent: true }));
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await expect(panel.locator('[data-permission="screenRecording"] [data-state-tone="ready"]')).toBeVisible();
  // The Grant button is gone; focus lands on the list's heading, not the page body.
  await expect(panel.getByRole('heading', { name: 'Permissions' })).toBeFocused();

  await page.evaluate(() => { (window as any).__computerCalls = []; });
  await panel.getByRole('button', { name: 'Remove TextEdit' }).click();
  await expect(panel).toContainText('No apps yet.');
  // Native removes the app from its current list (contract-r14): no status read first, no whole list sent.
  expect((await page.evaluate(() => (window as any).__computerCalls.map((c: any) => c.command)))[0]).toBe('computer_set_settings');
  await expect.poll(() => calls(page, 'computer_set_settings')).toEqual([{ settings: { removeApp: 'com.apple.TextEdit' } }]);
  await expect(panel.getByRole('heading', { name: 'Always-allowed apps' })).toBeFocused();
});

test('computer use settings move focus to the next Remove button', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  await expect(panel.getByRole('button', { name: 'Remove TextEdit' })).toBeVisible();
  await page.evaluate(() => (window as any).__previewComputerStatus({ allowedApps: [{ bundleId: 'com.apple.TextEdit', name: 'TextEdit' }, { bundleId: 'com.apple.Notes', name: 'Notes' }] }));
  await panel.getByRole('button', { name: 'Remove TextEdit' }).click();
  await expect(panel.getByRole('button', { name: 'Remove TextEdit' })).toHaveCount(0);
  await expect(panel.getByRole('button', { name: 'Remove Notes' })).toBeFocused();
});

test('Remove never loses an Always allow answered while it saves', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  await page.evaluate(() => { (window as any).__computerDelay = { computer_set_settings: 300 }; });
  await panel.getByRole('button', { name: 'Remove TextEdit' }).click();
  await page.evaluate(async () => {
    const { call } = await import('/src/bridge.ts' as string);
    const id = (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes', scope: 'act' });
    await call('computer_approval_answer', { id, decision: 'always' });
  });
  await expect.poll(() => calls(page, 'computer_set_settings')).toEqual([{ settings: { removeApp: 'com.apple.TextEdit' } }]);
  await expect(panel.getByRole('button', { name: 'Remove Notes' })).toBeVisible();
  await expect(panel.getByRole('button', { name: 'Remove TextEdit' })).toHaveCount(0);
  const apps = await page.evaluate(async () => {
    const { call } = await import('/src/bridge.ts' as string);
    return ((await call('computer_status')) as any).allowedApps.map((app: any) => app.bundleId);
  });
  expect(apps).toEqual(['com.apple.Notes']);
});

test('the settings mock validates a patch like native', async ({ page }) => {
  await openApp(page);
  const result = await page.evaluate(async () => {
    const { call } = await import('/src/bridge.ts' as string);
    const attempt = async (settings: unknown) => { try { return ((await call('computer_set_settings', { settings })) as any).allowedApps; } catch (err) { return String(err); } };
    const app = (bundleId: string, scope?: string) => ({ bundleId, name: bundleId, ...(scope ? { scope } : {}) });
    return {
      unknown: await attempt({ bogus: true }),
      badType: await attempt({ enabled: 'yes' }),
      badBundle: await attempt({ allowedApps: [app('bad id')] }),
      badRemove: await attempt({ removeApp: 'bad id' }),
      tooMany: await attempt({ allowedApps: Array.from({ length: 201 }, (_, i) => app(`com.example.a${i}`)) }),
      deduped: await attempt({ allowedApps: [app('com.a', 'view'), app('com.a', 'act'), app('com.b')] }),
      removed: await attempt({ removeApp: 'com.a' }),
    };
  });
  expect(result.unknown).toMatch(/unknown field `bogus`/);
  expect(result.badType).toMatch(/invalid type for `enabled`/);
  expect(result.badBundle).toMatch(/Invalid app "bad id"/);
  expect(result.badRemove).toMatch(/Invalid app "bad id"/);
  expect(result.tooMany).toMatch(/At most 200 always-allowed apps/);
  expect(result.deduped).toEqual([{ bundleId: 'com.a', name: 'com.a', scope: 'view' }, { bundleId: 'com.b', name: 'com.b', scope: 'act' }]);
  expect(result.removed).toEqual([{ bundleId: 'com.b', name: 'com.b', scope: 'act' }]);
});

test('computer use settings keep a switch on while a slow save runs', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const enable = panel.getByRole('switch', { name: 'Enable computer use' });
  await expect(enable).not.toBeChecked();
  // Every state a switch passes through, recorded in the page: a busy run can't race past the in-flight save the way
  // polling it from here could. Each entry is [pending (aria-disabled), checked].
  const record = (id: string) => panel.evaluate((root, id) => {
    const log: [boolean, boolean][] = (window as any).__switchLog = [];
    const note = () => {
      const input = root.querySelector<HTMLInputElement>(`#${id}`);
      const state: [boolean, boolean] = [input?.getAttribute('aria-disabled') === 'true', Boolean(input?.checked)];
      if (String(log.at(-1)) !== String(state)) log.push(state);
    };
    root.addEventListener('change', note);
    new MutationObserver(note).observe(root, { subtree: true, childList: true, attributes: true });
  }, id);
  // Pending showed the new value (and never the old one), then the switch settled on `settled`.
  const states = () => page.evaluate(() => {
    const log: [boolean, boolean][] = (window as any).__switchLog;
    return { pendingNew: log.some(([p, c]) => p && c), pendingOld: log.some(([p, c]) => p && !c), last: log.at(-1) };
  });
  const savedAs = (settled: boolean) => ({ pendingNew: true, pendingOld: false, last: [false, settled] });
  await page.evaluate(() => { (window as any).__computerDelay = { computer_set_settings: 400 }; });
  await record('computer-enabled');
  await enable.click();
  // Mid-save: the switch shows the new value (pending: aria-disabled, still focusable), not the old status; then it settles on.
  await expect.poll(states).toEqual(savedAs(true));
  await expect(enable).toBeChecked();
  // A slow failed save reverts.
  await page.evaluate(() => { (window as any).__computerFail = 'computer_set_settings'; });
  const terminals = panel.getByRole('switch', { name: 'Allow terminal apps' });
  await record('computer-terminals');
  await terminals.click();
  await expect(panel.getByRole('alert')).toHaveText('Computer use isn’t responding.');
  await expect(terminals).not.toBeChecked();
  await expect.poll(states).toEqual(savedAs(false));
});

test('a switch toggled with Space keeps focus and its node, slides its knob, and leaves the other switches usable', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const isolate = panel.locator('#computer-isolate');
  await expect(isolate).not.toBeChecked();
  await isolate.focus();
  await page.evaluate(() => {
    const w = window as any;
    w.__computerDelay = { computer_set_settings: 600 };
    const input = document.querySelector<HTMLInputElement>('#computer-isolate')!;
    w.__isolateNode = input; w.__sawBody = false; w.__knob = [];
    const tick = () => {
      if (document.activeElement === document.body) w.__sawBody = true;
      w.__knob.push(getComputedStyle(input, '::before').translate);
      if (w.__knob.length < 40) requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
  });
  await page.keyboard.press('Space');
  await expect(isolate).toBeChecked();
  await expect(isolate).toHaveAttribute('aria-disabled', 'true');
  // Only the toggled switch is pending; the others stay usable.
  for (const name of ['Enable computer use', 'Allow terminal apps', 'Allow screenshots']) {
    const other = panel.getByRole('switch', { name });
    await expect(other).toBeEnabled();
    await expect(other).not.toHaveAttribute('aria-disabled');
  }
  await expect(isolate).not.toHaveAttribute('aria-disabled');
  await expect(isolate).toBeFocused();
  await expect.poll(() => page.evaluate(() => (window as any).__knob.length)).toBe(40);
  const result = await page.evaluate(() => {
    const w = window as any;
    return { same: w.__isolateNode === document.querySelector('#computer-isolate'), sawBody: w.__sawBody, knobs: new Set(w.__knob).size };
  });
  // More than two values: the knob passes through in-between positions, not a jump from off to on.
  expect(result.same).toBe(true);
  expect(result.sawBody).toBe(false);
  expect(result.knobs).toBeGreaterThan(2);
  // A failed save reverts only that switch, keeps focus on it, and shows the error.
  await page.evaluate(() => { (window as any).__computerFail = 'computer_set_settings'; });
  await page.keyboard.press('Space');
  await expect(panel.getByRole('alert')).toHaveText('Computer use isn’t responding.');
  await expect(isolate).toBeChecked();
  await expect(isolate).toBeFocused();
});

test('computer use settings show a failed call inline and keep the old value', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const enable = panel.getByRole('switch', { name: 'Enable computer use' });
  await expect(enable).toBeVisible();
  await page.evaluate(() => { (window as any).__computerFail = 'computer_set_settings'; });
  await enable.click();
  await expect(panel.getByRole('alert')).toHaveText('Computer use isn’t responding.');
  await expect(enable).not.toBeChecked();
});

test('a failed first status read shows the error, not Loading…', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(() => { (window as any).__computerFail = 'computer_status'; });
  await page.keyboard.press('Meta+,');
  await settings(page).getByRole('tab', { name: 'Tools', exact: true }).click();
  await settings(page).getByRole('tab', { name: 'Computer use', exact: true }).click();
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  await expect(panel.getByRole('alert')).toBeVisible();
  await expect(panel.getByText('Loading…')).toHaveCount(0);
  await panel.getByRole('button', { name: 'Retry' }).click();
  await expect(panel.getByRole('switch', { name: 'Enable computer use' })).toBeVisible();
  await expect(panel.getByRole('alert')).toBeHidden();
});

test('computer use settings refresh on computer-changed and explain unsupported hosts', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  await expect(panel.getByRole('switch', { name: 'Enable computer use' })).toBeVisible();
  await page.evaluate(() => (window as any).__previewComputerStatus({ supported: false }));
  await expect(panel).toContainText('Computer use works on macOS only.');
  await expect(panel.getByRole('switch')).toHaveCount(0);
});

test('a background refresh (computer-changed, window focus) never disables the controls or drops focus', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const screenshots = panel.getByRole('switch', { name: 'Allow screenshots' });
  await screenshots.focus();
  await page.evaluate(() => {
    (window as any).__sawDisabled = false;
    const body = document.querySelector('.computer-settings-body')!;
    new MutationObserver(() => { if (body.querySelector('input:disabled, button:disabled')) (window as any).__sawDisabled = true; })
      .observe(body, { subtree: true, childList: true, attributes: true });
    (window as any).__previewComputerStatus({ allowTerminals: true });
    window.dispatchEvent(new Event('focus'));
  });
  await expect(panel.getByRole('switch', { name: 'Allow terminal apps' })).toBeChecked();
  await expect(panel.getByRole('switch', { name: 'Allow screenshots' })).toBeFocused();
  expect(await page.evaluate(() => (window as any).__sawDisabled)).toBe(false);
});

test('computer use settings warn when the stop hotkey is not registered', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true }));
  await expect(panel.locator('.computer-hotkey')).toContainText('Ready');
  await page.evaluate(() => (window as any).__previewComputerStatus({ hotkey: { registered: false, label: '⌃⌥⌘⎋' } }));
  await expect(panel.locator('.computer-hotkey .ds-warn')).toHaveText('Not available');
  // The about text no longer promises a hotkey that does nothing.
  await expect(panel.getByRole('img', { name: 'About Computer use' })).toHaveAttribute('aria-description', 'Agents can read and act in Mac apps in the background. The pointer never moves.');
});

test('computer use settings never warn about the stop hotkey while computer use is off', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  // Native holds the hotkey only while computer use is on, so off means unregistered.
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: false, hotkey: { registered: false, label: '⌃⌥⌘⎋' } }));
  await expect(panel.locator('.computer-hotkey')).toContainText('Active while computer use is on');
  await expect(panel.locator('.computer-hotkey .ds-warn')).toHaveCount(0);
  await expect(panel.getByRole('img', { name: 'About Computer use' })).toHaveAttribute('aria-description', /⌃⌥⌘⎋ stops them/);
  await panel.getByRole('switch', { name: 'Enable computer use' }).click();
  await expect(panel.locator('.computer-hotkey')).toContainText('Ready');
  await expect(panel.locator('.computer-hotkey .ds-warn')).toHaveCount(0);
  // Off again: the mock unregisters it, as native does, and the row goes back to neutral.
  await panel.getByRole('switch', { name: 'Enable computer use' }).click();
  await expect(panel.locator('.computer-hotkey')).toContainText('Active while computer use is on');
  await expect(panel.locator('.computer-hotkey')).toHaveAttribute('data-registered', 'false');
});

test('computer use settings list recent activity and append live entries', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const rows = panel.locator('.computer-activity-row');
  await expect(panel.getByRole('heading', { name: 'Recent activity' })).toBeVisible();
  await expect(rows).toHaveCount(3);
  await expect(rows.first()).toContainText('Typed “hello” and pressed cmd+s');
  await expect(rows.first()).toContainText('Claude Code · TextEdit · Make search feel instant');
  await expect(rows.first().locator('[data-state-tone="ready"]')).toBeAttached();
  await expect(rows.nth(1).locator('[data-state-tone="danger"]')).toBeAttached();
  await expect(rows.nth(1)).toContainText('Failed');
  // A denial is the user's choice: neutral, never red.
  await expect(rows.nth(2)).toContainText('Denied');
  await expect(rows.nth(2).locator('[data-state-tone="danger"], .ds-danger')).toHaveCount(0);
  await expect(rows.nth(2)).toHaveAttribute('data-outcome', 'denied');
  await page.evaluate(() => (window as any).__previewComputerActivity({ summary: '<b>Clicked</b> Save', agent: 'Codex', app: 'Notes' }));
  await expect(rows).toHaveCount(4);
  await expect(rows.first()).toContainText('<b>Clicked</b> Save');
  await expect(rows.first()).toContainText('Codex · Notes');
});

test('computer activity shows not done and old entries without an outcome', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const rows = panel.locator('.computer-activity-row');
  await expect(rows).toHaveCount(3);
  await page.evaluate(() => (window as any).__previewComputerActivity({ summary: 'Handed back', ok: false, outcome: 'not_done' }));
  await expect(rows.first()).toContainText('Not done');
  await expect(rows.first().locator('.ds-danger')).toHaveCount(0);
  await page.evaluate(() => (window as any).__previewComputerActivity({ summary: 'Clicked Buy', ok: false, outcome: undefined }));
  await expect(rows.first().locator('.ds-danger')).toHaveText('Failed');
});

test('disabling computer use settles pending approval and handoff', async ({ page }) => {
  await openComputerSettings(page);
  const tab = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const enable = tab.getByRole('switch', { name: 'Enable computer use' });
  await enable.click();
  await expect(enable).toBeChecked();
  await expect(enable).toBeFocused();
  // Turn it off with a slow save, and let an approval and a handoff arrive meanwhile.
  await page.evaluate(() => { (window as any).__computerDelay = { computer_set_settings: 600 }; });
  await enable.click();
  await page.evaluate(() => { (window as any).__previewComputerHandoff({ reason: 'Sign in' }); (window as any).__previewComputerApproval({ app: 'Notes' }); });
  await expect(approval(page)).toBeVisible();
  await expect(handoff(page)).toBeVisible();
  await expect(approval(page)).toBeHidden();
  await expect(handoff(page)).toBeHidden();
  await expect(enable).not.toBeChecked();
  await expect(enable).toBeFocused();
  expect(await calls(page, 'computer_approval_answer')).toEqual([]);
  expect(await calls(page, 'computer_handoff_answer')).toEqual([]);
});

test('an always answer announces computer-changed before it settles, and open Settings lists the app', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  await expect(panel.getByRole('button', { name: 'Remove TextEdit' })).toBeVisible();
  const log = await page.evaluate(async () => {
    const { call, subscribe } = await import('/src/bridge.ts');
    const events: string[] = [];
    const stops = await Promise.all(['computer-approval-done', 'computer-changed'].map(name => subscribe(name, (event: any) => events.push(event?.id ? `${name}:${event.id}` : name))));
    const act = (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes', scope: 'act' });
    const view = (window as any).__previewComputerApproval({ app: 'Notes', bundleId: 'com.apple.Notes', scope: 'view' });
    await call('computer_approval_answer', { id: act, decision: 'always' });
    stops.forEach(stop => stop());
    return { events, act, view };
  });
  expect(log.events).toEqual([`computer-approval-done:${log.view}`, 'computer-changed', `computer-approval-done:${log.act}`]);
  await expect(approval(page)).toHaveCount(0);
  await expect(panel.getByRole('button', { name: 'Remove Notes' })).toBeVisible();
});

/** A heading joined to its card takes the card header's min-height and top hairline, like Permissions'. */
const headingJoins = (page: Page, selector: string) => page.evaluate(selector => {
  const style = (element: Element) => getComputedStyle(element);
  const heading = style(document.querySelector(selector)!), reference = style(document.querySelector('#computer-permissions-heading')!);
  return heading.minHeight === reference.minHeight && heading.borderTopWidth === reference.borderTopWidth && reference.borderTopWidth !== '0px';
}, selector);

test('Settings notes the paused Always allow after a stop, and turning computer use off and on clears it', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const enable = panel.getByRole('switch', { name: 'Enable computer use' });
  await enable.click();
  await expect(enable).toBeChecked();
  await expect(panel).not.toContainText(PAUSED);
  await page.evaluate(() => (window as any).__previewComputerStop());
  const note = panel.locator('.computer-apps-paused');
  await expect(note).toHaveText(PAUSED);
  // Inside the always-allowed card, first, so its heading still joins the card.
  await expect(panel.locator('#computer-apps-heading + .computer-apps > .computer-apps-paused:first-child')).toHaveCount(1);
  expect(await headingJoins(page, '#computer-apps-heading')).toBe(true);
  await enable.click();
  await expect(enable).not.toBeChecked();
  await expect(note).toHaveCount(0);
  await enable.click();
  await expect(enable).toBeChecked();
  await expect(note).toHaveCount(0);
  expect(await page.evaluate(() => (window as any).__previewComputerApproval({}))).toBeTruthy();
  await expect(approval(page)).toBeVisible();
  await expect(approval(page).locator('.computer-approval-paused')).toHaveCount(0);
});

test('the activity mock sends an outcome with every entry, like native', async ({ page }) => {
  await openApp(page);
  const outcomes = await page.evaluate(async () => {
    const { subscribe } = await import('/src/bridge.ts' as string);
    const events: { outcome?: string }[] = [];
    await subscribe('computer-activity', (event: { outcome?: string }) => events.push(event));
    (window as any).__previewComputerActivity({});
    (window as any).__previewComputerActivity({ ok: false });
    (window as any).__previewComputerActivity({ ok: false, outcome: 'denied' });
    return events.map(event => event.outcome);
  });
  expect(outcomes).toEqual(['ok', 'failed', 'denied']);
});

test('recent activity from another day shows the day with the time', async ({ page }) => {
  await openComputerSettings(page);
  const at = Date.now() - 3 * 24 * 60 * 60 * 1000;
  await page.evaluate(at => (window as any).__previewComputerActivity({ at, summary: 'Clicked Old' }), at);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const time = panel.locator('.computer-activity-row', { hasText: 'Clicked Old' }).locator('time');
  const expected = await page.evaluate(at => new Date(at).toLocaleString([], { weekday: 'short', hour: 'numeric', minute: '2-digit' }), at);
  await expect(time).toHaveText(expected);
});

test('Open log says what went wrong, and "no log yet" only when it is missing', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const open = panel.getByRole('button', { name: 'Open log' });
  const error = panel.locator('.computer-activity-log-error');
  await page.evaluate(() => { (window as any).__revealFail = 'Permission denied'; });
  await open.click();
  await expect(error).toHaveText('Couldn’t open the activity log: Permission denied');
  await expect(error).not.toContainText('no activity log yet');
  await page.evaluate(() => { (window as any).__revealFail = 'This attachment is no longer on this computer.'; });
  await open.click();
  await expect(error).toHaveText('There is no activity log yet: it starts with the first action an agent takes.');
  await page.evaluate(() => { (window as any).__revealCalls = []; });
  await open.click();
  await expect.poll(() => page.evaluate(() => (window as any).__revealCalls)).toEqual([expect.stringMatching(/\/computer-activity\.jsonl$/)]);
  await expect(error).toBeHidden();
});

const mentionMenu = (page: Page) => page.locator('.file-mention-menu:not([aria-hidden="true"])');

test('with computer use off, @ and an app name offers one muted row that opens Computer use settings', async ({ page }) => {
  await openApp(page);
  await prompt(page).pressSequentially('Open @Saf');
  const hint = mentionMenu(page).locator('.file-mention-hint');
  await expect(hint).toHaveCount(1);
  await expect(hint.locator('strong')).toHaveText('Turn on computer use in Settings → Tools → Computer use to let agents use apps');
  await expect(mentionMenu(page).locator('.file-mention-app')).toHaveCount(0);
  await hint.click();
  await expect(settings(page).getByRole('tab', { name: 'Computer use', exact: true })).toHaveAttribute('aria-selected', 'true');
  await expect(settings(page).getByRole('switch', { name: /computer use/i }).first()).toBeVisible();
});

test('with computer use off, a query that starts no app name offers no hint', async ({ page }) => {
  await openApp(page);
  await prompt(page).pressSequentially('Open @zzq');
  await expect(mentionMenu(page)).toBeVisible();
  await page.waitForTimeout(300);
  await expect(mentionMenu(page).locator('.file-mention-hint')).toHaveCount(0);
});

test('turning computer use off drops the apps from the picker’s cached lists at once', async ({ page }) => {
  await openApp(page);
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true }));
  await prompt(page).pressSequentially('Open @Saf');
  await expect(mentionMenu(page).locator('.file-mention-app')).toHaveText([/Safari/]);
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: false }));
  await expect(mentionMenu(page).locator('.file-mention-app')).toHaveCount(0);
  // The same query again, inside the picker's 5 s cache: still no app.
  // The open picker makes the composer a combobox: type through the keyboard.
  await page.keyboard.press('Backspace');
  await page.keyboard.type('f');
  await page.waitForTimeout(200);
  await expect(mentionMenu(page).locator('.file-mention-app')).toHaveCount(0);
});

test('Isolate agents toggle saves isolateAgents, with computer use on or off', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const isolate = panel.getByRole('switch', { name: 'Isolate agents from PandaCode’s permissions' });
  await expect(isolate).not.toBeChecked();
  // Native isolates whenever the setting is on, so the switch works with computer use off too.
  await expect(isolate).toBeEnabled();
  await expect(isolate.locator('xpath=..').locator('small .ds-warn')).toHaveText('macOS then blocks them and PandaCode’s Git view from ~/Documents, ~/Desktop and ~/Downloads.');
  await isolate.click();
  await expect(isolate).toBeChecked();
  await expect.poll(async () => (await calls(page, 'computer_set_settings')).at(-1)).toEqual({ settings: { isolateAgents: true } });
  await expect(isolate).toBeFocused();
  expect(await page.evaluate(async () => (await (await import('/src/bridge.ts' as string)).call('computer_status', {})).isolationActive)).toBe(true);

  await panel.getByRole('switch', { name: 'Enable computer use' }).click();
  await expect(isolate).toBeEnabled();
  await isolate.click();
  await expect.poll(async () => (await calls(page, 'computer_set_settings')).at(-1)).toEqual({ settings: { isolateAgents: false } });
  expect(await page.evaluate(async () => (await (await import('/src/bridge.ts' as string)).call('computer_status', {})).isolationActive)).toBe(false);
});

test('Isolate agents warns about projects in protected folders', async ({ page }) => {
  await openComputerSettings(page);
  // Added after the page opened: turning the switch on reads the project list again.
  await page.evaluate(async () => {
    const { call } = await import('/src/bridge.ts' as string);
    await call('add_project', { path: '/Users/you/Documents/notes-app' });
    await call('add_project', { path: '/Users/you/Desktop/scratch' });
  });
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const isolate = panel.getByRole('switch', { name: 'Isolate agents from PandaCode’s permissions' });
  const note = panel.locator('.computer-isolate-projects');
  await expect(note).toHaveCount(0);
  await isolate.click();
  await expect(note).toHaveText('Agents in notes-app, scratch can’t read their folders while this is on. Move them out of ~/Documents, ~/Desktop or ~/Downloads, or turn this off.');
  await expect(note).toHaveClass(/ds-warn/);
  await expect(note).not.toContainText('orbit');
  await isolate.click();
  // Off again: the note stays, saying what turning it on would do.
  await expect(note).toHaveText('Turning this on would stop agents in notes-app, scratch from reading their folders. Move them out of ~/Documents, ~/Desktop or ~/Downloads first.');
});

test('Safety warnings wrap instead of being cut off at a narrow window', async ({ page }) => {
  await page.setViewportSize({ width: 1100, height: 900 });
  await openComputerSettings(page);
  await page.evaluate(async () => {
    const { call } = await import('/src/bridge.ts' as string);
    await call('add_project', { path: '/Users/you/Documents/a-project-with-a-rather-long-name' });
  });
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  await panel.getByRole('switch', { name: 'Isolate agents from PandaCode’s permissions' }).click();
  const smalls = panel.locator('.setting-row small');
  await expect(panel.locator('.computer-isolate-projects')).toBeVisible();
  const clipped = await smalls.evaluateAll(nodes => nodes
    .filter(node => (node as HTMLElement).offsetParent && node.scrollWidth > node.clientWidth + 1)
    .map(node => node.textContent));
  expect(clipped).toEqual([]);
  // Wrapping, not just fitting: the Isolate description takes more than one line.
  const isolate = panel.locator('.setting-row', { has: page.locator('#computer-isolate') }).locator('small').first();
  const lines = await isolate.evaluate(node => Math.round(node.getBoundingClientRect().height / parseFloat(getComputedStyle(node).lineHeight)));
  expect(lines).toBeGreaterThan(1);
});

test('the stop hotkey row names the other stops when it is not registered', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  await page.evaluate(() => (window as any).__previewComputerStatus({ enabled: true }));
  await page.evaluate(() => (window as any).__previewComputerStatus({ hotkey: { registered: false, label: '⌃⌥⌘⎋' } }));
  await expect(panel.locator('.computer-hotkey')).toContainText('Use Stop on the Computer use panel that shows while an agent works, or right-click PandaCode’s menu bar icon and choose Stop computer actions.');
});

test('an unreadable settings file shows its error and keeps computer use off', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  const enable = panel.getByRole('switch', { name: 'Enable computer use' });
  await expect(enable).toBeVisible();
  const settingsError = 'Computer use settings (/Users/me/Library/Application Support/PandaCode/computer-use.json) are invalid: expected value at line 1 column 1. Fix or delete the file.';
  await page.evaluate(patch => (window as any).__previewComputerStatus(patch), { settingsError, enabled: false, isolateAgents: true });
  const note = panel.locator('.computer-settings-file-error');
  await expect(note).toContainText('computer-use.json');
  await expect(note).toContainText('Until then computer use stays off and agents stay isolated.');
  await expect(panel.getByRole('switch', { name: 'Isolate agents from PandaCode’s permissions' })).toBeChecked();
  await enable.click();
  await expect(panel.getByRole('alert')).toContainText('are invalid');
  await expect(enable).not.toBeChecked();
});

test('each safety switch is described by its visible warning', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  await expect(panel.getByRole('switch', { name: 'Allow terminal apps' })).toHaveAccessibleDescription('Terminals, code editors, launchers, AI apps and remote desktops. Agents could run any command.');
  await expect(panel.getByRole('switch', { name: 'Isolate agents from PandaCode’s permissions' })).toHaveAccessibleDescription('macOS then blocks them and PandaCode’s Git view from ~/Documents, ~/Desktop and ~/Downloads.');
  await expect(panel.getByRole('switch', { name: 'Enable computer use' })).toHaveAccessibleDescription(/^While it’s on, work from schedules, .* runs isolated\..*can’t open ~\/Documents, ~\/Desktop or ~\/Downloads\.$/);
  await expect(panel.locator('.setting-row > div > .sr-only')).toHaveCount(0);
});
