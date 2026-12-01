import { expect, test, type Locator } from '@playwright/test';
import {
  activeFocusKey, allowUnvalidatedNames, BOAT_KEY, calls, card, cardDiscard, chooseMode, clickWhenArmed, connectBoat,
  clipboardWrites, configureRemote, connectSeed, connectThenRetarget, continueTo, dialog, discardAndOpenWorkbench,
  expectProbeInvalidation, expectRemoteEndpointAlignment, expectSlowAutosaveFocus, expectLiveAndFailedSaveFocus, emitPresence, errorFor, expectArmingIgnoresClick, expectDeviceBinding, expectCopyLabel, expectLaunchGate, expectNoInjection, fill, fleet, gateSaves, guideStep, hero,
  heroStartFreshGuard, holdSaves, hostileDevice, keepEditingOnCard, keyboardRemovesAtOnce, launchQuestion, liveLayer,
  mockPandaOs, notice, openPandaOs, openSavedWalkthrough, openWorkbenchDetected, ownCardReloads, pandaosCalls, panel, pickLaunch, pill, previewCall, recordCalls,
  recordOpenUrls, removeWorkbench, seedTargets, serverSeed, settle, SHOTS, shot, signInFromHero, stageTitle,
  start, startFailingLoad, startWizard, stubClipboard, walkTo, watchLive, watchText, wizard, XSS_NAME, XSS_TAG,
} from './pandaos-test-helpers';
import {
  expectCodeInsideWizard, expectDangerGate, expectNoOverflow, expectNoShift, footerLayout, progressInsets,
  expectBoatTabRefresh, expectGuideBarBorder, expectSettingsNav, rects, scrollPastStickyBar,
} from './pandaos-a11y-helpers';
test.describe.configure({ timeout: 60_000 });
test('PandaOS opens from Settings → Connections and from Go to anything', async ({ page }) => {
  await start(page);
  await expect(panel(page).getByRole('img', { name: /^This computer to boat server over SSH, then encrypted relay|^This computer to PandaOS box over Encrypted relay/ })).toBeVisible();
  await dialog(page).getByRole('button', { name: 'Back to the workspace', exact: true }).click();
  await expect(dialog(page)).toBeHidden();
  await page.locator('.search-trigger').click();
  await page.getByRole('textbox', { name: 'Search tasks and commands' }).fill('pandaos');
  await page.locator('#command-results').getByRole('button', { name: /PandaOS/ }).first().click();
  await expect(panel(page)).toBeVisible();
  await expect(dialog(page).getByRole('tab', { name: 'PandaOS', exact: true })).toHaveAttribute('aria-selected', 'true');
});
test('PandaOS Connect Configure keeps footer buttons within 36px of Agent CLIs at 1440×900', async ({ page }) => {
  await start(page, { width: 1440, height: 900 });
  await walkTo(page, 'connect', 'Configure');
  const clis = wizard(page).locator('fieldset').filter({ hasText: 'Agent CLIs on the box' });
  const buttons = wizard(page).locator('.pandaos-configure-footer .pandaos-actions');
  const section = (await clis.boundingBox())!, footer = (await buttons.boundingBox())!;
  const gap = footer.y - (section.y + section.height);
  expect(gap).toBeGreaterThanOrEqual(0);
  expect(gap).toBeLessThanOrEqual(36);
});
for (const { name, theme, width, scale } of [
  { name: 'dark theme', theme: 'dark' as const, width: 1440, scale: 1 },
  { name: 'light theme', theme: 'light' as const, width: 1440, scale: 1 },
  { name: 'narrow 540px at 100%', theme: 'dark' as const, width: 540, scale: 1 },
  { name: 'narrow 540px at 160%', theme: 'dark' as const, width: 540, scale: 1.6 },
]) {
  test(`PandaOS hero, topology and wizard fit in ${name}`, async ({ page }) => {
    await start(page, { theme, scale, width, height: 900 });
    await expect(page.locator('html')).toHaveAttribute('data-theme', theme);
    const topology = hero(page).locator('.pandaos-topology');
    await expect(topology).toHaveAttribute('data-state', 'idle');
    await expect(topology.locator('.pandaos-link-pill')).toHaveText('Not connected');
    await expect(hero(page).getByText('boat server · Not configured')).toBeVisible();
    const cta = hero(page).getByRole('button', { name: 'New setup wizard' });
    await expect(cta).toHaveCount(0);
    await expect(stageTitle(page)).toHaveText('Choose setup');
    await expect(wizard(page).locator('[role="radio"][data-mode]')).toHaveCount(4);
    await expectNoOverflow(page);
    await expectSettingsNav(page, width === 540);
    if (theme === 'light') await shot(page, 'hub-light');
    await configureRemote(page);
    await expect(cta).toBeVisible();
    await expect(topology).toHaveAttribute('aria-label', /^This computer to srv-01 over SSH, then encrypted relay: /);
    await wizard(page).getByRole('button', { name: 'Test SSH reachability' }).click();
    await expect(pill(page)).toHaveAttribute('data-tone', 'success');
    await continueTo(page, 'Walkthrough');
    await expectNoOverflow(page);
    if (width === 540 && SHOTS) {
      await wizard(page).locator('.pandaos-guide-bar').evaluate(bar => {
        const pane = bar.closest<HTMLElement>('.settings-content')!;
        pane.scrollTop += bar.getBoundingClientRect().top - pane.getBoundingClientRect().top - 8;
      });
      await shot(page, scale === 1 ? 'narrow-540' : 'narrow-160pct');
    }
    if (width === 540) await expectCodeInsideWizard(page);
  });
}
test('PandaOS review screenshots: dark walkthrough, the sticky bar scrolled, and Launch agent', async ({ page }) => {
  await start(page, { width: 1440, height: 900 }, [
    connectSeed('workbench', 'workbench'), serverSeed('server-lab', 'server-lab', '203.0.113.10'),
  ]);
  await shot(page, 'hub-dark');
  await configureRemote(page);
  if (SHOTS) await wizard(page).locator('.pandaos-configure-footer').evaluate(node => node.scrollIntoView({ block: 'end' }));
  await shot(page, 'configure-dark');
  await continueTo(page, 'Walkthrough');
  await shot(page, 'walkthrough-dark');
  const bar = wizard(page).locator('.pandaos-guide-bar'), stuck = await scrollPastStickyBar(page);
  expect(Math.abs(stuck.barTop)).toBeLessThanOrEqual(2);
  expect(stuck.first).toBeLessThan(stuck.barTop + stuck.height);
  await expectGuideBarBorder(bar);
  await continueTo(page, 'Launch agent');
  await expect(wizard(page).getByRole('button', { name: 'Launch agent on server' })).toBeEnabled();
  await shot(page, 'launch-dark');
});
test('PandaOS fleet cards: the subtitle never repeats the title or the setup and profile chips; a server card shows user@host, method and API host', async ({ page }) => {
  await start(page, {}, [
    connectSeed('seed-1', 'workbench'), serverSeed('srv-1', 'srv-01', '203.0.113.10'),
    ...['team-a', 'team-b'].map(name => ({ id: name, name, mode: 'boat-server', profile: 'server', boatApiUrl: 'https://boat.example.com/' + name + '/api/v1' })),
  ]);
  const title = (id: string) => card(page, id).locator('.pandaos-target-head strong'), where = (id: string) => card(page, id).locator('.pandaos-target-where');
  await expect(title('seed-1')).toHaveText('workbench');
  await expect(where('seed-1')).toHaveText('PandaCode Connect · 1 agent CLI');
  await expect(title('srv-1')).toHaveText('srv-01');
  await expect(where('srv-1')).toHaveText('root@203.0.113.10 · kexec · api.boat.example.com');
  for (const id of ['seed-1', 'srv-1']) {
    const subtitle = (await where(id).textContent())!, chips = await card(page, id).locator('.pandaos-chips .ds-chip').allTextContents();
    expect(subtitle).not.toBe(await title(id).textContent());
    for (const chip of chips) expect(subtitle.split(' · '), `${id} subtitle repeats the “${chip}” chip`).not.toContain(chip);
  }
  await expect(card(page, 'srv-1').locator('.pandaos-chips')).toContainText('Remote install');
  for (const team of ['team-a', 'team-b']) {
    const endpoint = 'boat.example.com/' + team + '/api/v1';
    await expect(where(team)).toHaveText(endpoint);
    await card(page, team).getByRole('button', { name: 'Launch agent: ' + team }).click();
    await expect(wizard(page).locator('.pandaos-summary div', { has: page.getByText('API host', { exact: true }) }).locator('dd')).toHaveText(endpoint);
  }
});
test('PandaOS connect: a seeded online box is detected, and saved setups open and remove', async ({ page }) => {
  await start(page, {}, [connectSeed('seed-1', 'workbench', { checkedSteps: ['agent-clis'] })]);
  const box = card(page, 'seed-1');
  await expect(box.locator('.pandaos-progress small')).toHaveText('1/6 steps');
  await expect(fleet(page)).toContainText('Sign in to PandaCode Connect to see your PandaOS boxes live.');
  await signInFromHero(page);
  await emitPresence(page, [['dev-this', 'This Mac', 'macOS', { current: true, host: false }], ['dev-studio', 'Studio iMac', 'macOS'], ['dev-panda', 'workbench', 'PandaOS (Linux)']]);
  const device = fleet(page).locator('.pandaos-device[data-device="dev-panda"]');
  await expect(device.getByRole('img', { name: 'Online' })).toBeVisible();
  await expect(fleet(page).locator('.pandaos-device')).toHaveCount(1);
  await expect(box.locator('.pandaos-status')).toHaveText('Online');
  await expect(box.locator('.pandaos-status')).toHaveAttribute('data-online', '');
  await expect(box.locator('.pandaos-progress small')).toHaveText('4/6 steps');
  await expect(hero(page).locator('.pandaos-topology')).toHaveAttribute('data-state', 'live');
  await openWorkbenchDetected(page, box);
  await removeWorkbench(page, box);
  await expect(device).toBeVisible();
});
for (const mode of ['connect', 'install-remote', 'install-usb']) {
  test(`PandaOS R22 ${mode} requires device-ID confirmation before detecting box-side Connect steps`, ({ page }) => expectDeviceBinding(page, mode));
}
test('PandaOS R23 Linux devices need explicit hosting for name and saved-ID matches', async ({ page }) => {
  await start(page, {}, [connectSeed('by-name', 'workbench'), ...['guest', 'no-flag'].map(id =>
    connectSeed(id, `saved-${id}`, { remoteDeviceId: id }))]);
  await signInFromHero(page);
  for (const [id, flags] of [['guest', { host: false }], ['no-flag', {}]] as const) {
    await emitPresence(page, [[`hosted-${id}`, 'other', 'Linux'], [id, 'workbench', 'Linux', flags]]);
    await expect(fleet(page).locator('.pandaos-device')).toHaveCount(1);
    await expect(fleet(page).locator(`[data-device="hosted-${id}"]`)).toBeVisible();
    await expect(card(page, 'by-name').locator('[data-online]')).toHaveCount(0);
    await expect(card(page, id).locator('[data-online]')).toHaveCount(0);
  }
});
test('PandaOS Enter keeps Continue focused during autosave, and Back stays on Choose', ({ page }) => expectSlowAutosaveFocus(page));
test('PandaOS R22 delayed Continue autosave preserves focus on the PandaOS Settings tab', ({ page }) => expectSlowAutosaveFocus(page, true));
test('PandaOS failed Continue autosave puts the banner and Retry save beside the focused Walkthrough heading', async ({ page }) => {
  await start(page, {}, Array.from({ length: 50 }, (_, index) => connectSeed(`full-${index + 1}`, `box-${index + 1}`)));
  await walkTo(page, 'connect', 'Configure');
  await fill(page, '#pandaos-device', 'one-too-many');
  await wizard(page).locator('[data-action="save"]').click();
  await expect(panel(page).getByRole('alert')).toHaveText('Couldn’t save: Use up to 50 PandaOS targets.');
  const banner = notice(wizard(page), 'Couldn’t save: Use up to 50 PandaOS targets.');
  await continueTo(page, 'Walkthrough');
  const heading = stageTitle(page), retry = wizard(page).getByRole('button', { name: 'Retry save', exact: true });
  await expect(heading).toBeFocused();
  for (const item of [heading, banner, retry]) await expect(item).toBeInViewport({ ratio: 1 });
  expect(await retry.evaluate(button => button.getBoundingClientRect().top - document.querySelector('#pandaos-stage-title')!.getBoundingClientRect().bottom)).toBeLessThanOrEqual(48);
  await expect(fleet(page).locator('.pandaos-target')).toHaveCount(50);
});
test('PandaOS load error offers Retry, which recovers once loading works', async ({ page }) => {
  await startFailingLoad(page);
  const error = notice(fleet(page), 'Couldn’t load saved setups: The settings folder is read-only.');
  await error.getByRole('button', { name: 'Retry' }).click();
  await expect(error).toBeVisible();
  await page.evaluate(() => { delete (window as any).__pandaosLoadError; });
  await fleet(page).getByRole('button', { name: 'Retry' }).click();
  await expect(fleet(page).locator('[data-notice]')).toHaveCount(0);
  await expect(fleet(page)).toContainText('No PandaOS boxes or saved setups yet.');
  expect((await pandaosCalls(page, 'pandaos_load')).length).toBeGreaterThanOrEqual(3);
  await walkTo(page, 'connect', 'Walkthrough');
  await expect(fleet(page).locator('.pandaos-target')).toHaveCount(1);
});
test('PandaOS Retry: busy while it runs, keeps focus on failure, then moves focus to the wizard CTA with a live announcement', async ({ page }) => {
  await startFailingLoad(page);
  const news = await watchLive(page), seen = await watchText(page, '[data-focus-key="reload"]');
  const retry = fleet(page).locator('[data-focus-key="reload"]');
  await retry.focus();
  await page.keyboard.press('Enter');
  await expect.poll(seen).toContain('Retrying…');
  await expect(retry).toHaveText('Retry');
  await expect(retry).not.toHaveAttribute('aria-busy', 'true');
  await expect(retry).toBeFocused();
  await expect.poll(async () => (await news()).join(' | ')).toContain('The settings folder is read-only.');
  await page.evaluate(() => { delete (window as any).__pandaosLoadError; });
  await page.keyboard.press('Enter');
  await expect(fleet(page).locator('[data-notice]')).toHaveCount(0);
  await expect(wizard(page).locator('[data-mode="connect"]')).toBeFocused();
  await expect.poll(async () => (await news()).join(' | ')).toContain('PandaOS setups loaded');
});
for (const moveFocus of [false, true]) test('PandaOS R24 delayed Retry with saved setups ' + (moveFocus ? 'preserves tab focus' : 'focuses the fleet'), async ({ page }) => {
  await mockPandaOs(page, 'pandaos_load', 'await window.__retryGate;');
  await startFailingLoad(page, [connectSeed('seed-1', 'workbench')]);
  await page.evaluate(() => {
    const w = window as any;
    delete w.__pandaosLoadError;
    w.__retryGate = new Promise(resolve => { w.__finishRetry = resolve; });
  });
  const retry = fleet(page).getByRole('button', { name: 'Retry' }), tab = dialog(page).getByRole('tab', { name: 'PandaOS', exact: true });
  await retry.press('Enter');
  await expect(retry).toHaveAttribute('aria-busy', 'true');
  if (moveFocus) { await tab.focus(); await expect(tab).toBeFocused(); }
  await page.evaluate(() => (window as any).__finishRetry());
  await expect(card(page, 'seed-1')).toBeVisible();
  await expect(moveFocus ? tab : card(page, 'seed-1').getByRole('button', { name: 'Open in wizard: workbench' })).toBeFocused();
});
test('PandaOS saved cards: Launch agent jumps to Launch at Ask first, Start a new setup confirms, double-click advances', async ({ page }) => {
  await start(page, {}, [connectSeed('seed-1', 'workbench')]);
  const box = card(page, 'seed-1');
  await wizard(page).locator('[data-mode="install-usb"]').dblclick();
  await expect(stageTitle(page)).toHaveText('Configure');
  await expect(wizard(page).locator('[data-profile="headless"]')).toHaveAttribute('aria-checked', 'true');
  await discardAndOpenWorkbench(page, box);
  await continueTo(page, 'Walkthrough');
  await continueTo(page, 'Launch agent');
  await wizard(page).locator('[data-launch-mode="full"]').click();
  await expect(wizard(page).locator('.pandaos-safety')).toHaveAttribute('data-tone', 'warn');
  await box.getByRole('button', { name: 'Launch agent: workbench' }).click();
  await expect(stageTitle(page)).toHaveText('Launch agent');
  await expect(wizard(page).locator('[data-launch-mode="ask"]')).toHaveAttribute('aria-pressed', 'true');
  await expect(wizard(page).locator('[data-launch-mode="full"]')).toHaveAttribute('aria-pressed', 'false');
  await expect(wizard(page).locator('.pandaos-safety')).toHaveAttribute('data-tone', 'success');
  await expect(wizard(page).locator('.pandaos-summary')).toContainText('workbench');
  await heroStartFreshGuard(page, box);
  await walkTo(page, 'connect', 'Configure');
  await fill(page, '#pandaos-device', 'lab-2');
  await continueTo(page, 'Walkthrough');
  const cards = fleet(page).locator('.pandaos-target');
  await expect(cards).toHaveCount(2);
  await expect(cards.nth(0)).toHaveAttribute('data-target', 'seed-1');
  await expect(cards.nth(1)).toContainText('lab-2');
});
for (const { action, label, confirmText, landing } of [
  { action: 'open', label: 'Open in wizard: workbench', confirmText: 'Discard & open', landing: 'Configure' },
  { action: 'launch', label: 'Launch agent: workbench', confirmText: 'Discard & launch', landing: 'Launch agent' },
]) {
  test(`PandaOS unsaved-changes guard on a saved card’s ${action === 'open' ? 'Open in wizard' : 'Launch agent'} asks inline, naming both setups`, async ({ page }) => {
    await start(page, {}, [connectSeed('seed-1', 'workbench')]);
    const box = card(page, 'seed-1'), confirm = liveLayer(box, 'pandaos-card-confirm');
    await box.getByRole('button', { name: 'Open in wizard: workbench' }).click();
    await expect(stageTitle(page)).toHaveText('Configure');
    await expect(confirm).toHaveCount(0);
    await fill(page, '#pandaos-device', 'workbench-unsaved');
    await keepEditingOnCard(page, box, confirm, action, label, confirmText);
    await box.getByRole('button', { name: label }).click();
    await confirm.getByRole('button', { name: confirmText }).click();
    await expect(confirm).toHaveCount(0);
    await expect(stageTitle(page)).toHaveText(landing);
    if (action === 'open') await expect(wizard(page).locator('#pandaos-device')).toHaveValue('workbench');
    else {
      await expect(wizard(page).locator('.pandaos-summary')).toContainText('workbench');
      await expect(wizard(page).locator('.pandaos-summary')).not.toContainText('workbench-unsaved');
      await expect(wizard(page).locator('[data-launch-mode="ask"]')).toHaveAttribute('aria-pressed', 'true');
    }
    expect((await pandaosCalls(page, 'pandaos_save_target')).some(args => args.target.name === 'workbench-unsaved')).toBe(false);
  });
}

test('PandaOS names with quotes or markup are refused by validation and render inert', async ({ page }) => {
  await startWizard(page, 'connect', 'Configure');
  const topology = hero(page).locator('.pandaos-topology');
  for (const name of [XSS_NAME, XSS_TAG, '<script>alert(1)</script>', "box'1"]) {
    await fill(page, '#pandaos-device', name);
    await expect(errorFor(page, 'deviceName')).toHaveText('The device name can’t contain spaces, quotes or shell symbols.');
    await expect(wizard(page).locator('#pandaos-device')).toHaveAttribute('aria-invalid', 'true');
    await expect(topology).toHaveAttribute('aria-label', `This computer to ${name} over Encrypted relay: Not connected`);
    await expect(topology.locator('.pandaos-node').nth(1)).toHaveText(name);
    await expectNoInjection(page);
  }
  await wizard(page).locator('.pandaos-actions [data-action="next"]').press('Enter');
  await expect(stageTitle(page)).toHaveText('Configure');
  expect(await pandaosCalls(page, 'pandaos_save_target')).toHaveLength(0);
  await wizard(page).locator('[data-step="0"]').click();
  await walkTo(page, 'boat-server', 'Configure');
  for (const name of [XSS_NAME, XSS_TAG]) {
    await fill(page, '#pandaos-label', name);
    await expect(errorFor(page, 'label')).toHaveText('The name can’t contain <, >, " or \'.');
  }
  await expectNoInjection(page);
});
test('PandaOS escapes hostile names returned by IPC in cards, aria-labels, devices, confirmations and the hero', async ({ page }) => {
  await allowUnvalidatedNames(page);
  await start(page, {}, [connectSeed('evil-1', XSS_NAME, { agentClis: [] }),
    { id: 'evil-2', name: XSS_TAG, mode: 'boat-server', profile: 'server', boatApiUrl: 'https://api.boat.example.com/api/v1' }]);
  const first = card(page, 'evil-1'), second = card(page, 'evil-2');
  await expect(first.locator('.pandaos-target-head strong')).toHaveText(XSS_NAME);
  await expect(second.locator('.pandaos-target-head strong')).toHaveText(XSS_TAG);
  await expect(first.getByRole('button', { name: `Open in wizard: ${XSS_NAME}`, exact: true })).toBeVisible();
  await expect(first.getByRole('button', { name: `Launch agent: ${XSS_NAME}`, exact: true })).toBeVisible();
  await expect(second.getByRole('button', { name: `Remove ${XSS_TAG}`, exact: true })).toBeVisible();
  await expectNoInjection(page);
  await hostileDevice(page, first);
  await expectNoInjection(page);
  await first.getByRole('button', { name: `Open in wizard: ${XSS_NAME}`, exact: true }).click();
  await expect(stageTitle(page)).toHaveText('Configure');
  await expect(hero(page).locator('.pandaos-topology')).toHaveAttribute('aria-label', new RegExp(`^This computer to ${XSS_NAME.replace(/[()]/g, '\\$&')} over Encrypted relay: `));
  await second.getByRole('button', { name: `Remove ${XSS_TAG}`, exact: true }).click();
  await expect(liveLayer(second, 'pandaos-card-confirm').locator('.pandaos-confirm-q')).toHaveText(`Remove ${XSS_TAG}?`);
  await expect(second.getByRole('group', { name: `Remove ${XSS_TAG}?` })).toBeVisible();
  await expectNoInjection(page);
});
test('PandaOS fleet repaint keeps focus on the second card’s Launch agent, not the first', async ({ page }) => {
  await start(page, {}, [connectSeed('seed-1', 'workbench'), connectSeed('seed-2', 'lab-box')]);
  await signInFromHero(page);
  const first = card(page, 'seed-1'), launchSecond = card(page, 'seed-2').getByRole('button', { name: 'Launch agent: lab-box' });
  await launchSecond.focus();
  await emitPresence(page, [['dev-panda', 'workbench', 'PandaOS (Linux)']]);
  await expect(first.locator('.pandaos-status')).toHaveText('Online');
  await expect(launchSecond).toBeFocused();
});
for (const [focus, neighbor] of [['card', true], ['card', false], ['tab', true], ['tab', false]] as const) {
  test(`PandaOS R23 delayed removal with focus on ${focus} and ${neighbor ? 'a neighbor' : 'no neighbor'}`, async ({ page }) => {
    await mockPandaOs(page, 'pandaos_delete_target', 'await window.__pandaosDeleteGate;');
    await start(page, {}, [connectSeed('gone-1', 'ghost'), ...(neighbor ? [connectSeed('next-1', 'nexus')] : [])]);
    await page.evaluate(() => {
      const win = window as any;
      win.__pandaosDeleteGate = new Promise(resolve => { win.__finishPandaOsDelete = resolve; });
    });
    const box = card(page, 'gone-1'), news = await watchLive(page);
    await box.getByRole('button', { name: 'Remove ghost' }).click();
    const remove = box.getByRole('button', { name: 'Remove setup' });
    await remove.press('Enter');
    await expect.poll(() => pandaosCalls(page, 'pandaos_delete_target')).toEqual([{ id: 'gone-1' }]);
    await expect(remove).toBeFocused();
    const tab = dialog(page).getByRole('tab', { name: 'PandaOS', exact: true });
    if (focus === 'tab') await tab.focus();
    await page.evaluate(() => (window as any).__finishPandaOsDelete());
    await expect(box).toHaveCount(0);
    await expect.poll(async () => (await news()).join(' | ')).toContain('Setup removed');
    const fallback = neighbor ? card(page, 'next-1').getByRole('button', { name: 'Open in wizard: nexus' })
      : wizard(page).locator('[data-mode="connect"]');
    await expect(focus === 'tab' ? tab : fallback).toBeFocused();
  });
}
for (const moveFocus of [false, true]) test('PandaOS R24 failed removal stays in its card and ' + (moveFocus ? 'preserves tab focus' : 'focuses Cancel'), async ({ page }) => {
  await mockPandaOs(page, 'pandaos_delete_target', 'await window.__deleteGate;');
  await start(page, {}, [connectSeed('gone-1', 'ghost'), connectSeed('next-1', 'nexus')]);
  await page.evaluate(() => { const w = window as any; w.__deleteGate = new Promise(resolve => { w.__finishDelete = resolve; }); });
  const box = card(page, 'gone-1'), cancel = box.getByRole('button', { name: 'Cancel' });
  const tab = dialog(page).getByRole('tab', { name: 'PandaOS', exact: true });
  const top = async () => (await rects(page, '.pandaos-wizard', '.pandaos'))[0].y;
  await box.getByRole('button', { name: 'Remove ghost' }).click();
  await expect(cancel).toBeFocused();
  await seedTargets(page, [connectSeed('next-1', 'nexus')]);
  const before = await top();
  await box.getByRole('button', { name: 'Remove setup' }).press('Enter');
  await expect.poll(() => pandaosCalls(page, 'pandaos_delete_target')).toEqual([{ id: 'gone-1' }]);
  if (moveFocus) { await tab.focus(); await expect(tab).toBeFocused(); }
  await page.evaluate(() => (window as any).__finishDelete());
  const failed = box.locator('.pandaos-remove-error');
  await expect(failed).toHaveText('Couldn’t remove: This PandaOS target no longer exists.');
  await expect(failed).toBeVisible();
  await expect(moveFocus ? tab : cancel).toBeFocused();
  expect(await top(), 'wizard vertical shift after the card error').toBe(before);
  await cancel.press('Enter');
  await expect(box.getByRole('button', { name: 'Remove ghost' })).toBeFocused();
});
test('PandaOS hero Sign in with GitHub: one device-code card, focus on Copy code, then Manage Remote access', async ({ page }) => {
  await start(page);
  await expect(hero(page)).toContainText('PandaCode Connect is off');
  await page.evaluate(() => { (window as any).__signInDelay = 3_000; });
  await hero(page).locator('[data-focus-key="hero-sign-in"]').focus();
  await page.keyboard.press('Enter');
  const signIn = hero(page).locator('.pandaos-signin');
  await expect(signIn.locator('.pandaos-user-code')).toHaveText('WDJB-MJHT');
  await expect(signIn).toContainText('Waiting for approval in your browser');
  await expect(signIn.getByRole('button', { name: 'Cancel' })).toBeVisible();
  await expect(page.locator('.pandaos-signin')).toHaveCount(1);
  await expect(page.locator('.pandaos-user-code')).toHaveCount(1);
  await expect(signIn.getByRole('button', { name: 'Copy code' })).toBeFocused();
  expect(await activeFocusKey(page)).toBe('copy-code');
  await expect(hero(page).locator('[data-focus-key="hero-sign-in"]')).toHaveAttribute('aria-busy', 'true');
  await expect(hero(page).locator('[data-focus-key="hero-sign-in"]')).not.toHaveAttribute('disabled', /.*/);
  await expect(hero(page)).toContainText('Signed in as @octocat', { timeout: 10_000 });
  await expect(page.locator('.pandaos-signin')).toHaveCount(0);
  await expect(hero(page).getByRole('button', { name: 'Manage Remote access' })).toBeFocused();
  expect(await activeFocusKey(page)).toBe('manage-remote');
});
test('PandaOS sign-in card: Open github.com/login/device, an inline fallback when the browser fails, Copy code follows Label in Name (WCAG 2.5.3)', async ({ page }) => {
  await stubClipboard(page);
  await recordOpenUrls(page);
  await page.addInitScript(() => { (window as any).__openUrlFail = true; (window as any).__signInDelay = 60_000; });
  await start(page);
  await hero(page).getByRole('button', { name: 'Sign in with GitHub' }).click();
  const signIn = hero(page).locator('.pandaos-signin');
  await expect(signIn.locator('.pandaos-user-code')).toHaveText('WDJB-MJHT');
  const open = signIn.getByRole('button', { name: 'Open github.com/login/device' });
  const fallback = signIn.locator('.pandaos-note[data-tone="warn"]');
  await expect(signIn.getByRole('alert')).toHaveCount(0);
  await expect(fallback).toHaveText('Couldn’t open the browser automatically — open https://github.com/login/device and enter the code.');
  expect(await page.evaluate(() => (window as any).__openUrls)).toEqual(['https://github.com/login/device']);
  await page.evaluate(() => { (window as any).__openUrlFail = false; });
  await open.click();
  await expect(fallback).toHaveCount(0);
  expect(await page.evaluate(() => (window as any).__openUrls)).toHaveLength(2);
  await expectCopyLabel(page, '.pandaos-hero [data-action="copy-code"]', 'Copy code');
  expect(await clipboardWrites(page)).toEqual(['WDJB-MJHT']);
});
test('PandaOS R21 delayed GitHub sign-in announces the code and keeps focus on Device name', async ({ page }) => {
  await mockPandaOs(page, 'remote_sign_in_start',
    'return window.__signInStartGate.then(() => ({ userCode: "WDJB-MJHT", verificationUri: "https://github.com/login/device", expiresIn: 900 }));', 'preview-remote');
  await page.addInitScript(() => {
    const preview = window as any;
    preview.__signInDelay = 60_000;
    preview.__signInStartGate = new Promise(resolve => { preview.__releaseSignInStart = resolve; });
  });
  await start(page);
  const news = await watchLive(page), signIn = hero(page).locator('[data-focus-key="hero-sign-in"]');
  await signIn.click();
  await expect(signIn).toHaveAttribute('aria-busy', 'true');
  await walkTo(page, 'connect', 'Configure');
  const name = wizard(page).getByRole('textbox', { name: 'Device name' });
  await name.fill('in-progress');
  await expect(name).toBeFocused();
  await expect(hero(page).locator('.pandaos-user-code')).toHaveCount(0);
  await page.evaluate(() => (window as any).__releaseSignInStart());
  await expect(hero(page).locator('.pandaos-user-code')).toHaveText('WDJB-MJHT');
  await expect.poll(async () => (await news()).join(' ')).toContain('GitHub sign-in code is ready');
  expect(await page.evaluate(() => document.activeElement?.id)).toBe(await name.getAttribute('id'));
  await expect(name).toHaveValue('in-progress');
});
test('PandaOS walkthrough sign-in owns the only device-code card, focuses Copy code, and Cancel returns to its button', async ({ page }) => {
  await page.addInitScript(() => { (window as any).__signInDelay = 60_000; });
  await startWizard(page, 'connect', 'Walkthrough');
  const local = guideStep(page, 'local-connect');
  await local.getByRole('button', { name: 'Sign in with GitHub' }).click();
  await expect(local.locator('.pandaos-user-code')).toHaveText('WDJB-MJHT');
  await expect(local).toContainText('Waiting for approval in your browser');
  await expect(local.getByRole('button', { name: 'Copy code' })).toBeFocused();
  await expect(page.locator('.pandaos-signin[data-signin-card]')).toHaveCount(1);
  await expect(hero(page).locator('.pandaos-signin-badge')).toHaveText('Signing in…');
  await local.getByRole('button', { name: 'Cancel' }).click();
  await expect(page.locator('.pandaos-user-code')).toHaveCount(0);
  await expect(local.getByRole('button', { name: 'Sign in with GitHub' })).toBeFocused();
  await expect(local.locator('[data-notice].pandaos-field-error')).toHaveCount(0);
  await expect(hero(page)).toContainText('PandaCode Connect is off');
  await expect(hero(page).getByRole('button', { name: 'Sign in with GitHub' })).toBeEnabled();
  await expect(local.locator('.pandaos-detected')).toHaveCount(0);
});
test('PandaOS editing a connected boat API URL updates the form live and keeps Tab focus', async ({ page }) => {
  await recordCalls(page);
  await start(page);
  await connectBoat(page, 'boat.dev');
  const setup = wizard(page), url = setup.locator('#pandaos-boat-url');
  await url.fill('https://api.myboat.example.com/api/v1');
  expect(await setup.getByText('boat is connected', { exact: true }).count()).toBe(0);
  await expect(url).toBeFocused();
  await url.press('Tab');
  // Tab may skip buttons, depending on the browser's keyboard navigation setting.
  const probe = setup.getByRole('button', { name: 'Check /healthz' });
  if (await probe.evaluate(el => el === document.activeElement)) await page.keyboard.press('Tab');
  await expect(setup.locator('#pandaos-boat-key')).toBeFocused();
  await expect(setup.getByRole('button', { name: 'Connect boat server' })).toBeVisible();
  await expect(setup.locator('[data-boat-other-host]')).toHaveText('PandaCode is currently connected to boat.dev. Connecting this server replaces that boat connection.');
  await expect(hero(page).locator('.pandaos-topology')).toHaveAttribute('data-state', 'idle');
  await continueTo(page, 'Walkthrough');
  await expect(guideStep(page, 'boat-connect').locator('.pandaos-detected')).toHaveCount(0);
  await expect(guideStep(page, 'boat-connect').locator('.pandaos-note[data-tone="warn"]')).toContainText('connected to boat.dev');
  await continueTo(page, 'Launch agent');
  await expect(wizard(page).locator('.pandaos-summary')).toContainText('Not connected (PandaCode uses boat.dev)');
  expect(await calls(page, 'cloud_connect')).toHaveLength(1);
});
test('PandaOS connecting another boat server asks to replace inline; Cancel keeps the old one, Replace switches', async ({ page }) => {
  await recordCalls(page);
  await start(page);
  await connectThenRetarget(page, 'https://api.myboat.example.com/api/v1');
  await wizard(page).getByRole('button', { name: 'Connect boat server' }).click();
  const confirm = wizard(page).getByRole('group', { name: 'Replace connection to boat.dev with api.myboat.example.com?' });
  await expect(confirm).toBeVisible();
  await expect(confirm.getByRole('button', { name: 'Cancel' })).toBeFocused();
  expect(await calls(page, 'cloud_connect')).toHaveLength(1);
  await confirm.getByRole('button', { name: 'Cancel' }).click();
  await expect(confirm).toHaveCount(0);
  await expect(wizard(page).getByRole('button', { name: 'Connect boat server' })).toBeFocused();
  await expect(hero(page)).toContainText('boat server · Connected to boat.dev');
  await wizard(page).locator('#pandaos-boat-key').fill(BOAT_KEY);
  await wizard(page).getByRole('button', { name: 'Connect boat server' }).click();
  await confirm.getByRole('button', { name: 'Replace connection' }).click();
  await expect(wizard(page).getByText('boat is connected')).toBeVisible();
  await expect(hero(page)).toContainText('boat server · Connected to api.myboat.example.com');
  expect((await calls(page, 'cloud_connect')).map(args => args.options.apiUrl)).toEqual(['https://boat.dev/api/v1', 'https://api.myboat.example.com/api/v1']);
});
test('PandaOS boat replace confirm is bound to its URL: editing drops it, Confirm sends the new URL only', async ({ page }) => {
  await recordCalls(page);
  await start(page);
  await connectThenRetarget(page, 'https://one.boat.example.com/api/v1');
  await wizard(page).getByRole('button', { name: 'Connect boat server' }).click();
  const confirm = liveLayer(wizard(page), 'pandaos-replace-confirm');
  await expect(confirm).toContainText('Replace connection to boat.dev with one.boat.example.com?');
  const url = wizard(page).locator('#pandaos-boat-url');
  await url.fill('https://two.boat.example.com/api/v1');
  await expect(confirm).toHaveCount(0);
  await expect(url).toBeFocused();
  expect(await calls(page, 'cloud_connect')).toHaveLength(1);
  await url.blur();
  await wizard(page).locator('#pandaos-boat-key').fill(BOAT_KEY);
  await wizard(page).getByRole('button', { name: 'Connect boat server' }).click();
  await expect(confirm).toContainText('Replace connection to boat.dev with two.boat.example.com?');
  await confirm.getByRole('button', { name: 'Replace connection' }).click();
  await expect(hero(page)).toContainText('boat server · Connected to two.boat.example.com');
  const connects = await calls(page, 'cloud_connect');
  expect(connects.map(args => args.options.apiUrl)).toEqual(['https://boat.dev/api/v1', 'https://two.boat.example.com/api/v1']);
  expect(JSON.stringify(connects)).not.toContain('one.boat.example.com');
});
test('PandaOS double-clicking Remove on a default-named setup never deletes it; an armed click or the keyboard still removes', async ({ page }) => {
  await start(page, {}, [connectSeed('dflt-1', 'pandaos'), connectSeed('dflt-2', 'pandaos-2')]);
  const box = card(page, 'dflt-1'), remove = box.getByRole('button', { name: 'Remove pandaos', exact: true });
  const confirmRemove = box.getByRole('button', { name: 'Remove setup' }), deletes = () => pandaosCalls(page, 'pandaos_delete_target');
  await expect(box.locator('.pandaos-target-head strong')).toHaveText('pandaos');
  await remove.dblclick();
  await expect(box).toHaveAttribute('data-confirming', 'remove');
  await settle(page);
  expect(await deletes()).toEqual([]);
  await expect(box).toHaveCount(1);
  await box.getByRole('button', { name: 'Cancel' }).click();
  await remove.click();
  await expectArmingIgnoresClick(page, confirmRemove, async () => {
    expect(await deletes()).toEqual([]);
    await expect(box).toHaveAttribute('data-confirming', 'remove');
  });
  await confirmRemove.click();
  await expect(box).toHaveCount(0);
  expect(await deletes()).toEqual([{ id: 'dflt-1' }]);
  await keyboardRemovesAtOnce(page, deletes);
  await expect(wizard(page).locator('[data-mode="connect"]')).toBeFocused();
});
test('PandaOS a remote install is called by its saved name everywhere, and Discard never reads "to X and open X?"', async ({ page }) => {
  await start(page, {}, [serverSeed('srv-a', 'srv-01', '203.0.113.10'), serverSeed('srv-b', 'srv-01', '198.51.100.7')]);
  const a = card(page, 'srv-a'), b = card(page, 'srv-b'), node = hero(page).locator('.pandaos-topology .pandaos-node').nth(1);
  await expect(a.locator('.pandaos-target-head strong')).toHaveText('srv-01');
  await expect(a.locator('.pandaos-target-where')).toHaveText('root@203.0.113.10 · kexec · api.boat.example.com');
  await expect(b.locator('.pandaos-target-where')).toHaveText(/^root@198\.51\.100\.7 · /);
  await a.getByRole('button', { name: 'Open in wizard: srv-01' }).first().click();
  await expect(node).toHaveText('srv-01');
  await expect(hero(page).locator('.pandaos-topology')).toHaveAttribute('aria-label', 'This computer to srv-01 over SSH: Not connected');
  const question = (box: Locator) => liveLayer(box, 'pandaos-card-confirm').locator('.pandaos-target-note');
  const never = /Discard unsaved changes to (.+) and (open|launch) \1\?$/;
  await ownCardReloads(page, a, question);
  await b.getByRole('button', { name: 'Open in wizard: srv-01' }).click();
  await expect(question(b)).toHaveText('Discard unsaved changes to srv-01 and open srv-01 (198.51.100.7)?');
  await expect(question(b)).not.toHaveText(never);
  await b.getByRole('button', { name: 'Keep editing' }).click();
  await fill(page, '#pandaos-device', 'srv-02');
  await expect(node).toHaveText('srv-02');
  await b.getByRole('button', { name: 'Launch agent: srv-01' }).click();
  await expect(question(b)).toHaveText('Discard unsaved changes to srv-02 and launch srv-01?');
  await b.getByRole('button', { name: 'Discard & launch' }).click();
  await expect(stageTitle(page)).toHaveText('Launch agent');
  await expect(wizard(page).locator('.pandaos-summary')).toContainText('root@198.51.100.7:22');
  await expect(node).toHaveText('srv-01');
});
test('PandaOS R8 risky Connect launch at 1440×940: Auto and a permissive Ask harness open the danger check with 0px shift, one row inside the viewport', async ({ page }) => {
  await recordCalls(page);
  await start(page, { width: 1440, height: 940 });
  await walkTo(page, 'connect', 'Launch agent');
  await wizard(page).locator('[data-action="toggle-harnesses"]').click();
  const news = await watchLive(page), launch = wizard(page).getByRole('button', { name: 'Launch setup agent' });
  for (const [harness, mode, name] of [['claude', 'auto', 'Claude Code'], ['codex', 'ask', 'Codex']] as const) {
    const label = `${name} ${mode}`;
    await pickLaunch(page, harness, mode);
    await launch.scrollIntoViewIfNeeded();
    const before = await footerLayout(page);
    await launch.click();
    const group = await expectLaunchGate(page, launchQuestion(name, 'connect'), news);
    expectNoShift(before, await footerLayout(page), `${label} check open`);
    await expectDangerGate(group, label, 940);
    await group.getByRole('button', { name: 'Cancel' }).click();
    await expect(group).toBeHidden();
    await expect(launch).toBeFocused();
    expectNoShift(before, await footerLayout(page), `${label} check closed`);
  }
  await wizard(page).locator('.pandaos-launch-main').getByRole('button', { name: 'Review in chat' }).click();
  await expect(dialog(page)).toBeHidden();
  await expect(page.locator('#prompt')).toHaveValue(/Hard safety gates/);
  expect(await calls(page, 'send_message')).toEqual([]);
});
test('PandaOS Connect and boat server guard Auto and unprompted Ask first launches', async ({ page }) => {
  await recordCalls(page);
  await startWizard(page, 'connect', 'Launch agent');
  await wizard(page).locator('[data-action="toggle-harnesses"]').click();
  const news = await watchLive(page), launch = wizard(page).locator('.pandaos-launch-main [data-action="launch"]');
  for (const [harness, mode, question] of [['claude', 'full', launchQuestion('Claude Code', 'full')], ['claude', 'auto', launchQuestion('Claude Code', 'connect')],
    ['codex', 'ask', launchQuestion('Codex', 'connect')], ['codex', 'auto', launchQuestion('Codex', 'connect')]] as const) {
    await pickLaunch(page, harness, mode);
    await launch.click();
    const gate = await expectLaunchGate(page, question, news);
    await expect(gate).not.toContainText('erases');
    await gate.getByRole('button', { name: 'Cancel' }).click();
    await expect(launch).toBeFocused();
  }
  await wizard(page).locator('[data-step="0"]').click();
  await walkTo(page, 'boat-server', 'Launch agent', () => fill(page, '#pandaos-boat-url', 'https://api.boat.example.com/api/v1'));
  await expect(wizard(page).getByRole('button', { name: 'Full access', exact: true })).toBeEnabled();
  await pickLaunch(page, 'claude', 'full');
  await launch.click();
  await (await expectLaunchGate(page, launchQuestion('Claude Code', 'full'), news)).getByRole('button', { name: 'Cancel' }).click();
  if (!await wizard(page).locator('[data-harness="codex"]').isVisible()) await wizard(page).locator('[data-action="toggle-harnesses"]').click();
  for (const mode of ['auto', 'ask'] as const) {
    await pickLaunch(page, 'codex', mode);
    await launch.click();
    const gate = await expectLaunchGate(page, launchQuestion('Codex', 'boat'), news);
    await gate.getByRole('button', { name: 'Cancel' }).click();
    await expect(launch).toBeFocused();
  }
  await pickLaunch(page, 'claude', 'auto');
  await launch.click();
  const gate = await expectLaunchGate(page, launchQuestion('Claude Code', 'boat'), news);
  await clickWhenArmed(gate.getByRole('button', { name: 'Start anyway' }), () => expect(dialog(page)).toBeHidden({ timeout: 2_000 }));
  await expect.poll(async () => (await calls(page, 'chat_create')).map(args => args.mode)).toEqual(['auto']);
  await expect.poll(() => calls(page, 'send_message').then(messages => messages.length)).toBe(1);
});
test('PandaOS R12 fleet progress tracks end at one right edge with mixed-digit counts (1/6 and 0/NN steps)', async ({ page }) => {
  await start(page, {}, [connectSeed('seed-1', 'workbench', { checkedSteps: ['agent-clis'] }), serverSeed('seed-2', 'lab-box', '198.51.100.7')]);
  await expect(card(page, 'seed-1').locator('.pandaos-progress small')).toHaveText('1/6 steps');
  await expect(card(page, 'seed-2').locator('.pandaos-progress small')).toHaveText(/^0\/\d{2} steps$/);
  const [one, two] = await progressInsets(page);
  expect(Math.abs(one.inset - two.inset), JSON.stringify([one, two])).toBeLessThanOrEqual(1);
});
test('PandaOS R12 a slow save holds the draft: New, another saved setup and Discard are ignored until it lands, and no id crosses drafts', async ({ page }) => {
  await holdSaves(page);
  await start(page, {}, [connectSeed('seed-1', 'lab-box')]);
  await walkTo(page, 'connect', 'Configure');
  await fill(page, '#pandaos-device', 'draft-a');
  const lab = card(page, 'seed-1'), save = wizard(page).locator('.pandaos-actions [data-action="save"]');
  const saves = () => pandaosCalls(page, 'pandaos_save_target'), device = wizard(page).locator('#pandaos-device');
  const names = () => fleet(page).locator('.pandaos-target-head strong').allTextContents().then(list => list.sort());
  const heroAsk = hero(page).getByRole('group', { name: /^Discard unsaved changes to .+ and start a new setup\?$/ });
  let release = await gateSaves(page);
  await save.click();
  await expect(save).toHaveAttribute('aria-busy', 'true');
  for (const button of [hero(page).getByRole('button', { name: 'New setup wizard' }), lab.getByRole('button', { name: 'Open in wizard: lab-box' }),
    lab.getByRole('button', { name: 'Launch agent: lab-box' })]) await button.click();
  await settle(page);
  await expect(heroAsk).toHaveCount(0);
  await expect(lab.getByRole('group')).toHaveCount(0);
  await expect(device).toHaveValue('draft-a');
  await release();
  await expect(save).not.toHaveAttribute('aria-busy', 'true');
  await expect.poll(names).toEqual(['draft-a', 'lab-box']);
  const [first] = await saves(), draftId = await fleet(page).locator('.pandaos-target', { hasText: 'draft-a' }).getAttribute('data-target');
  expect(first.target).toMatchObject({ name: 'draft-a', mode: 'connect' });
  expect(first.target.id).toBeUndefined();
  await fill(page, '#pandaos-device', 'draft-a2');
  await lab.getByRole('button', { name: 'Open in wizard: lab-box' }).click();
  const ask = cardDiscard(lab, 'open', 'lab-box');
  await expect(ask).toBeVisible();
  release = await gateSaves(page);
  await save.click();
  await expect(save).toHaveAttribute('aria-busy', 'true');
  await ask.getByRole('button', { name: 'Discard & open' }).click();
  await settle(page);
  await expect(device).toHaveValue('draft-a2');
  await expect(stageTitle(page)).toHaveText('Configure');
  await release();
  await expect(save).not.toHaveAttribute('aria-busy', 'true');
  expect((await saves()).map(args => [args.target.id, args.target.name])).toEqual([[undefined, 'draft-a'], [draftId, 'draft-a2']]);
  await expect.poll(names).toEqual(['draft-a2', 'lab-box']);
  await expect(device).toHaveValue('draft-a2');
});
test('PandaOS R23 preview Boat Connect refuses unsafe IP literals', async ({ page }) => {
  await start(page);
  for (const ip of ['169.254.169.254', '0.0.0.0']) {
    await expect(previewCall(page, 'cloud_connect', { provider: 'boat', key: BOAT_KEY, options: { apiUrl: `https://${ip}/api/v1` } }))
      .rejects.toThrow('The boat probe refused an unsafe destination address.');
  }
  const connections = await previewCall(page, 'cloud_connections', {});
  expect(connections).toContainEqual(expect.objectContaining({ provider: 'boat', connected: false }));
});
test('PandaOS R11 switching harness or approvals under an open risky-launch check aborts it; Start anyway never launches the wrong harness', async ({ page }) => {
  await recordCalls(page);
  await startWizard(page, 'connect', 'Launch agent');
  await wizard(page).locator('[data-action="toggle-harnesses"]').click();
  const news = await watchLive(page), launch = wizard(page).getByRole('button', { name: 'Launch setup agent' });
  for (const switchTo of ['[data-harness="claude"]', '[data-launch-mode="auto"]']) {
    await pickLaunch(page, 'codex', 'ask');
    await launch.click();
    await expectLaunchGate(page, launchQuestion('Codex', 'connect'), news);
    // The switch and a keyboard Start anyway (detail 0, never debounced) on the button that was open, in one task.
    await page.evaluate(selector => {
      const startAnyway = document.querySelector<HTMLElement>('.pandaos-confirm--danger [data-action="launch-confirm"]')!;
      document.querySelector<HTMLElement>(`.pandaos-wizard ${selector}`)!.click();
      startAnyway.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, detail: 0 }));
    }, switchTo);
    await expect(wizard(page).locator('.pandaos-launch-footer')).not.toHaveAttribute('data-confirming', /.*/);
    await settle(page);
    expect([...await calls(page, 'chat_create'), ...await calls(page, 'send_message')], switchTo).toEqual([]);
    await expect(dialog(page)).toBeVisible();
  }
  await pickLaunch(page, 'claude', 'auto');
  await launch.click();
  const gate = await expectLaunchGate(page, launchQuestion('Claude Code', 'connect'), news);
  const confirm = gate.getByRole('button', { name: 'Start anyway' });
  await expectArmingIgnoresClick(page, confirm, () => expect(gate).toBeVisible());
  await confirm.press('Enter');
  await expect(dialog(page)).toBeHidden();
  await expect.poll(() => calls(page, 'chat_create')).toEqual([expect.objectContaining({ provider: 'claude', mode: 'auto' })]);
});
test('PandaOS R11 ticking a step while a saved setup has unsaved edits saves only checkedSteps onto the saved copy', async ({ page }) => {
  await start(page, {}, [serverSeed('srv-1', 'srv-01', '203.0.113.10', { checkedSteps: [] })]);
  await openSavedWalkthrough(page, 'srv-1', 'srv-01');
  const inline = guideStep(page, 'boat-connect').locator('#pandaos-boat-url-inline');
  await inline.fill('https://api.other.example.com/api/v1');
  expect(await pandaosCalls(page, 'pandaos_save_target')).toHaveLength(0);
  await wizard(page).locator('#pandaos-check-preflight').check();
  await expect.poll(async () => (await pandaosCalls(page, 'pandaos_save_target')).length).toBe(1);
  const [{ target }] = await pandaosCalls(page, 'pandaos_save_target');
  expect(target).toMatchObject({ id: 'srv-1', name: 'srv-01', host: '203.0.113.10', domain: 'boat.example.com', acmeEmail: 'ops@example.com', checkedSteps: ['preflight'] });
  expect(JSON.stringify(target)).not.toContain('api.other.example.com');
  await expect(inline).toHaveValue('https://api.other.example.com/api/v1');
  await expect(card(page, 'srv-1').locator('.pandaos-target-where')).toHaveText('root@203.0.113.10 · kexec · api.boat.example.com');
});
test('PandaOS R21 a checklist tick made while Save configuration is pending persists', async ({ page }) => {
  await holdSaves(page);
  await start(page, {}, [serverSeed('srv-1', 'srv-01', '203.0.113.10')]);
  const saved = card(page, 'srv-1'), check = wizard(page).locator('#pandaos-check-preflight');
  const savedSteps = async () => (await pandaosCalls(page, 'pandaos_save_target')).map(args => args.target.checkedSteps);
  await saved.getByRole('button', { name: 'Open in wizard: srv-01' }).click();
  const release = await gateSaves(page);
  await wizard(page).getByRole('button', { name: 'Save configuration' }).click();
  await expect.poll(savedSteps).toEqual([[]]);
  await wizard(page).locator('.pandaos-step[data-step="2"]').click();
  await expect(stageTitle(page)).toHaveText('Walkthrough');
  await check.check();
  expect(await savedSteps()).toEqual([[]]);
  await release();
  await expect.poll(savedSteps).toEqual([[], ['preflight']]);
  await expect(check).toBeChecked();
  await expect(saved.locator('.pandaos-progress small')).toHaveText(/^1\/\d+ steps$/);
  await dialog(page).getByRole('button', { name: 'Back to the workspace' }).click();
  await openPandaOs(page);
  await openSavedWalkthrough(page, 'srv-1', 'srv-01');
  await expect(check).toBeChecked();
});
test('PandaOS R21 reopening keeps an in-flight tick; checklist writes serialize and failures stay scoped', async ({ page }) => {
  await holdSaves(page);
  await start(page, {}, [serverSeed('srv-1', 'srv-01', '203.0.113.10'), connectSeed('other', 'workbench')]);
  await openSavedWalkthrough(page, 'srv-1', 'srv-01');
  const check = wizard(page).locator('#pandaos-check-preflight'), saves = () => pandaosCalls(page, 'pandaos_save_target').then(list => list.map(args => args.target.checkedSteps));
  const release = await gateSaves(page);
  await check.check();
  await expect.poll(saves).toEqual([['preflight']]);
  const saved = card(page, 'srv-1'), progress = saved.locator('.pandaos-progress small');
  await expect(progress).toHaveText(/^0\/\d+ steps$/);
  await saved.getByRole('button', { name: 'Open in wizard: srv-01', exact: true }).click();
  await expect(stageTitle(page)).toHaveText('Configure');
  await expect(saved.getByRole('button', { name: 'Discard & open' })).toHaveCount(0);
  await wizard(page).locator('.pandaos-step[data-step="2"]').click();
  await expect(stageTitle(page)).toHaveText('Walkthrough');
  await expect(check).toBeChecked();
  await wizard(page).locator('#pandaos-check-dns').check();
  expect(await saves()).toEqual([['preflight']]);
  await release();
  await expect.poll(saves).toEqual([['preflight'], ['preflight', 'dns']]);
  await expect(progress).toHaveText(/^2\/\d+ steps$/);
  await expect(check).toBeChecked();
  await dialog(page).getByRole('button', { name: 'Back to the workspace', exact: true }).click();
  await openPandaOs(page);
  await openSavedWalkthrough(page, 'srv-1', 'srv-01');
  await expect(check).toBeChecked();
  const reject = await gateSaves(page);
  await check.uncheck();
  await expect.poll(saves).toEqual([['preflight'], ['preflight', 'dns'], ['dns']]);
  await card(page, 'other').getByRole('button', { name: 'Open in wizard: workbench', exact: true }).click();
  await expect(wizard(page).locator('#pandaos-device')).toHaveValue('workbench');
  const banners = await watchText(page, '[data-wizard-error]');
  await reject('Delayed checklist write failed');
  await settle(page);
  expect((await banners()).join(' ')).not.toContain('Delayed checklist write failed');
  await expect(wizard(page).locator('.pandaos-walkthrough-error')).toHaveCount(0);
});
test('PandaOS R14 switching a saved setup to another mode and saving drops the prior mode’s stale checkedSteps', async ({ page }) => {
  await start(page, {}, [serverSeed('srv-1', 'srv-01', '203.0.113.10', { checkedSteps: [], connectPandaCode: true })]);
  await openSavedWalkthrough(page, 'srv-1', 'srv-01');
  for (const id of ['preflight', 'held-disks', 'panda-connect']) await wizard(page).locator(`#pandaos-check-${id}`).check();
  const lastSaved = async () => (await pandaosCalls(page, 'pandaos_save_target')).at(-1)?.target;
  await expect.poll(async () => (await lastSaved())?.checkedSteps).toEqual(['preflight', 'held-disks', 'panda-connect']);
  await wizard(page).locator('.pandaos-step[data-step="0"]').click();
  await chooseMode(page, 'connect');
  await continueTo(page, 'Configure');
  await wizard(page).getByRole('button', { name: 'Save configuration' }).click();
  await expect.poll(async () => (await lastSaved())?.mode).toBe('connect');
  expect((await lastSaved())!.checkedSteps).toEqual(['panda-connect']);
});
test('PandaOS R19 SSH reachability focuses the invalid port', async ({ page }) => {
  await startWizard(page, 'install-remote', 'Configure');
  await fill(page, '#pandaos-ssh-host', '198.51.100.10');
  const port = wizard(page).locator('#pandaos-ssh-port');
  await port.fill('65536');
  await wizard(page).getByRole('button', { name: 'Test SSH reachability' }).click();
  await expect(port).toHaveAttribute('aria-invalid', 'true');
  await expect(port).toBeFocused();
  expect(await pandaosCalls(page, 'pandaos_probe_ssh')).toHaveLength(0);
});
test('PandaOS R17 typing clears health and an older probe cannot replace the latest result', ({ page }) => expectProbeInvalidation(page));
test('PandaOS R17 a different same-host API prefix leaves the remote setup unchecked', ({ page }) => expectRemoteEndpointAlignment(page));
test('PandaOS R17 keeps focus on live updates, replaces Remove with Launch and restores focus after Escape or save failure', ({ page }) => expectLiveAndFailedSaveFocus(page));
test('PandaOS R18 returning from Cloud sandboxes refreshes the boat badge, form and checklist', ({ page }) => expectBoatTabRefresh(page));
