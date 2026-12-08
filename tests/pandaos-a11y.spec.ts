import { expect, test, type Locator } from '@playwright/test';
import {
  activeFocusKey, BOAT_KEY, card, cardDiscard, chooseMode, configureRemote, connectSeed, connectThenRetarget,
  continueTo, dialog, expectPill, expectSingleDiscardQuestion, fill, fleet, gateSaves, holdSaves, guideStep, hero, launchQuestion, liveLayer,
  mockPandaOs, openPandaOs, openSavedWalkthrough, pandaosCalls, panel, pill, settle, signInFromHero, serverSeed, slotEm, stageTitle, start, startWizard, toggleLabel,
  walkTo, watchLive, wizard,
} from './pandaos-test-helpers';
import {
  expect320Reflow, expectLaunchSizeStability, expectLongConfigureError, expectBoatErrorPosition, expectCodeScrollMask, expectDesktopDiscardAndPrimary, expectForcedColorFocus, expectNarrowGuideBar, expectPhaseLabelFits, expectSettingsNav,
  badgeDots, codeBlockAudit, contrastAgainstCard, edge, escapeCancels, escapeFleetAndHero, expectCodeTabStops,
  expectConfirm, expectDangerInk, expectForcedColorsSettings, expectFullText, expectNoOverflow, expectNoShift, expectOnlineNews,
  expectNarrowSshLayout, expectPrimaryAction, expectSegmentContrast, expectSteady, expectSteadyTyping, expectTightCardConfirm,
  expectBoatConfirmLayout, expectBoatKeyRow, expectTitleLineHeight, sshToMethodGap, focusedStep, forcedStepRules,
  grayTextLook, instant, knobLook, launchFooterGap, LONG_NAME, mediaRule, noteLook, paintsOnTop, R9_VIEWPORTS,
  r9ShiftTour, recordFocus, rects, expectUnclipped,
} from './pandaos-a11y-helpers';
test.describe.configure({ timeout: 60_000 });
test('PandaOS forced colors: invalid inputs, warning notes and a 0% progress track keep a visible edge', async ({ page }) => {
  await page.emulateMedia({ forcedColors: 'active' });
  await start(page, {}, [connectSeed('seed-1', 'workbench', { checkedSteps: [] })]);
  await walkTo(page, 'install-usb', 'Configure');
  await wizard(page).locator('[data-profile="server"]').click();
  await wizard(page).locator('[data-seg="trustMode"][data-value="multi-tenant"]').click();
  await fill(page, '#pandaos-domain', 'localhost');
  await expect(wizard(page).locator('#pandaos-domain')).toHaveAttribute('aria-invalid', 'true');
  await expect(card(page, 'seed-1').locator('[role="progressbar"]')).toHaveAttribute('aria-valuenow', '0');
  if (await page.evaluate(() => matchMedia('(forced-colors: active)').matches)) {
    const invalid = await edge(page, '#pandaos-domain'), warn = await edge(page, '.pandaos-note[data-tone="warn"]', 'Left');
    const track = await edge(page, '.pandaos-fleet .pandaos-progress-track');
    expect(invalid).toMatchObject({ style: 'dashed', width: 2 });
    expect(warn).toMatchObject({ style: 'solid', width: 4 });
    expect(track.style).toBe('solid');
    expect(track.width).toBeGreaterThanOrEqual(1);
    for (const { color } of [invalid, warn, track]) expect(color).not.toMatch(/^(transparent|rgba\(0, 0, 0, 0\))$/);
  }
  const media = '(forced-colors:active)';
  expect((await mediaRule(page, media, '.pandaos-field>input[aria-invalid="true"]'))?.top).toBe('2px dashed linktext');
  expect((await mediaRule(page, media, '.pandaos-note[data-tone="warn"]'))?.left).toBe('4px solid highlight');
  expect((await mediaRule(page, media, '.pandaos .pandaos-progress-track'))?.top).toBe('1px solid canvastext');
});
test('PandaOS reduced motion: transitions and animations stop, and run again without the preference', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await start(page);
  await chooseMode(page, 'install-remote');
  const motion = (selector: string) => page.locator(selector).first().evaluate(node => {
    const style = getComputedStyle(node);
    return { transition: style.transitionDuration, animation: style.animationName, animationDuration: style.animationDuration };
  });
  for (const selector of ['.pandaos-step', '.pandaos-mode', '.pandaos-preview']) {
    const { transition, animation, animationDuration } = await motion(selector);
    expect(instant(transition), `${selector} transition ${transition}`).toBe(true);
    expect(animation === 'none' || instant(animationDuration), `${selector} animation ${animation}`).toBe(true);
  }
  await continueTo(page, 'Configure');
  for (const selector of ['.pandaos-profile', '.pandaos-cli']) expect(instant((await motion(selector)).transition), selector).toBe(true);
  await page.emulateMedia({ reducedMotion: 'no-preference' });
  expect(instant((await motion('.pandaos-profile')).transition)).toBe(false);
  await wizard(page).locator('[data-step="0"]').click();
  expect((await motion('.pandaos-preview')).animation).toBe('pandaos-rise');
});
for (const theme of ['light', 'dark'] as const) {
  test(`PandaOS ${theme} theme contrast (WCAG 1.4.11): off switches, input edges and the progress track clear 3:1`, async ({ page }) => {
    await start(page, { theme }, [connectSeed('seed-1', 'workbench', { checkedSteps: [] })]);
    await walkTo(page, 'connect', 'Configure');
    await expect(wizard(page).locator('#pandaos-t3Connect')).not.toBeChecked();
    const checks: [string, string, 'border' | 'shadow'][] = [
      ['off switch ring', '.pandaos-toggle-card .ds-toggle:not(:checked)', 'shadow'],
      ['input border', '.pandaos-field > input', 'border'],
      ['progress track border', '.pandaos-fleet .pandaos-progress-track', 'border'],
    ];
    for (const [name, selector, pick] of checks) {
      const { ratio, color } = await contrastAgainstCard(page, selector, pick);
      expect(ratio, `${theme} ${name} (${color}) contrast ${ratio.toFixed(2)}:1`).toBeGreaterThanOrEqual(3);
    }
    if (theme === 'light') expect((await contrastAgainstCard(page, '#pandaos-device', 'background')).luminance).toBeGreaterThan(0.85);
  });
}
test('PandaOS one access error: Continue with no access shows a single inline error, tied to the switches, announced once', async ({ page }) => {
  await startWizard(page, 'connect', 'Configure');
  await toggleLabel(page, 'pandaConnect').click();
  await expect(wizard(page).locator('#pandaos-pandaConnect')).not.toBeChecked();
  const news = await watchLive(page), message = 'Pick a way to reach the box to continue.';
  await wizard(page).locator('.pandaos-actions [data-action="next"]').click();
  await expect(stageTitle(page)).toHaveText('Configure');
  await expect(wizard(page).getByText(message, { exact: true })).toHaveCount(1);
  await expect(wizard(page).locator('.pandaos-error')).toHaveCount(0);
  await expect(wizard(page).getByRole('alert')).toHaveCount(0);
  for (const key of ['pandaConnect', 't3Connect', 't3Direct']) {
    await expect(wizard(page).locator(`#pandaos-${key}`)).toHaveAttribute('aria-describedby', 'pandaos-access-error');
    await expect(wizard(page).locator(`#pandaos-${key}`)).toHaveAttribute('aria-invalid', 'true');
  }
  await expect.poll(news).toEqual([message]);
  await settle(page);
  expect((await news()).filter(text => text === message)).toHaveLength(1);
  await toggleLabel(page, 'pandaConnect').click();
  await expect(wizard(page).getByText(message, { exact: true })).toHaveCount(0);
});
test('PandaOS all four inline confirmations (Remove, Discard, Replace, Disconnect) are named groups and announce their question', async ({ page }) => {
  await start(page, {}, [connectSeed('seed-1', 'workbench'), connectSeed('seed-2', 'lab-box')]);
  const news = await watchLive(page);
  await card(page, 'seed-1').getByRole('button', { name: 'Remove workbench' }).click();
  const remove = await expectConfirm(page, 'Remove workbench?', news);
  await expect(remove).toHaveAttribute('aria-describedby', 'pandaos-remove-note-seed-1');
  await remove.getByRole('button', { name: 'Cancel' }).click();
  await card(page, 'seed-1').getByRole('button', { name: 'Open in wizard: workbench' }).click();
  await fill(page, '#pandaos-device', 'workbench-2');
  await card(page, 'seed-2').getByRole('button', { name: 'Launch agent: lab-box' }).click();
  const discard = await expectConfirm(page, 'Discard unsaved changes to workbench-2 and launch lab-box?', news);
  await expectSingleDiscardQuestion(card(page, 'seed-2'));
  await discard.getByRole('button', { name: 'Keep editing' }).click();
  await hero(page).getByRole('button', { name: 'Start a new setup' }).click();
  const fresh = await expectConfirm(page, 'Discard unsaved changes to workbench-2 and start a new setup?', news);
  await fresh.getByRole('button', { name: 'Start fresh' }).click();
  await connectThenRetarget(page, 'https://boat.dev/team-b/api/v1', 'boat.dev', '/team-a/api/v1');
  await wizard(page).getByRole('button', { name: 'Connect boat server' }).click();
  const replace = await expectConfirm(page, 'Replace connection to boat.dev/team-a/api/v1 with boat.dev/team-b/api/v1?', news);
  await expect(replace.locator('#pandaos-boat-replace-question')).toBeVisible();
  await replace.getByRole('button', { name: 'Replace connection' }).click();
  await expect(wizard(page).getByText('boat is connected')).toBeVisible();
  await wizard(page).locator('[data-action="boat-disconnect"]').click();
  const disconnect = await expectConfirm(page, 'Disconnect boat for all tasks?', news);
  await expect(disconnect.getByRole('button', { name: 'Cancel' })).toBeFocused();
});
test('PandaOS R8 no-shift Remove: a visible reassurance note, and the card, its neighbour and the wizard move 0px', async ({ page }) => {
  await start(page, {}, [connectSeed('seed-1', 'workbench'), connectSeed('seed-2', 'lab-box')]);
  const box = card(page, 'seed-1'), note = box.locator('#pandaos-remove-note-seed-1');
  // Measured from the page's top (.pandaos), so scrolling the Remove button into view is not a shift.
  const layout = () => rects(page, '.pandaos-fleet .pandaos-target, .pandaos-target-head, .pandaos-card-footer, .pandaos-wizard', '.pandaos');
  const before = await layout();
  await box.getByRole('button', { name: 'Remove workbench' }).click();
  await expect(box).toHaveAttribute('data-confirming', 'remove');
  await expect(note).toHaveText('Only this saved entry is removed; the box and keys stay.');
  await expect(note).toBeVisible();
  const question = (await box.getByText('Remove workbench?', { exact: true }).boundingBox())!;
  expect(question.y + question.height).toBeLessThanOrEqual((await note.boundingBox())!.y);
  const look = () => noteLook(note);
  await expect.poll(async () => (await look()).opacity).toBe(1);
  const seen = await look();
  expect(seen.w).toBeGreaterThan(40);
  expect(seen.h).toBeGreaterThan(8);
  expect(seen).toMatchObject({ visibility: 'visible', srOnly: false });
  expect(seen.clip).not.toMatch(/inset\(50%\)/);
  expectNoShift(before, await layout(), 'Remove open', 0);
  await box.getByRole('button', { name: 'Cancel' }).click();
  await expect(note).toHaveCount(0);
  expectNoShift(before, await layout(), 'Remove closed', 0);
});
test('PandaOS inline Discard on a fleet card keeps the scroll near the card and names both setups', async ({ page }) => {
  await start(page, { width: 1280, height: 760 }, [connectSeed('seed-1', 'workbench'), connectSeed('seed-2', 'lab-box')]);
  await card(page, 'seed-1').getByRole('button', { name: 'Open in wizard: workbench' }).click();
  await fill(page, '#pandaos-device', 'workbench-edit');
  const other = card(page, 'seed-2');
  await other.evaluate(node => node.scrollIntoView({ block: 'center' }));
  const before = (await other.boundingBox())!.y;
  await other.getByRole('button', { name: 'Open in wizard: lab-box' }).click();
  await expect(liveLayer(other, 'pandaos-card-confirm').locator('#pandaos-discard-question')).toHaveText('Discard unsaved changes to workbench-edit and open lab-box?');
  await expectSingleDiscardQuestion(other);
  await expect(other.getByRole('button', { name: 'Keep editing' })).toBeFocused();
  expect(Math.abs((await other.boundingBox())!.y - before), 'the card stays put').toBeLessThanOrEqual(2);
  await expect(other).toBeInViewport();
  await expect(hero(page).locator('[data-region-confirm="discard"]')).toHaveCount(0);
  await other.getByRole('button', { name: 'Discard & open' }).click();
  await expect(wizard(page).locator('#pandaos-device')).toHaveValue('lab-box');
});
test('PandaOS walkthrough sign-in: one card in the DOM, Copy code focused, then focus lands on the next step’s Copy (never Wrap or <body>)', async ({ page }) => {
  await page.addInitScript(() => { (window as any).__signInDelay = 2_500; });
  await startWizard(page, 'connect', 'Walkthrough');
  await guideStep(page, 'local-connect').getByRole('button', { name: 'Sign in with GitHub' }).click();
  await expect(guideStep(page, 'local-connect').locator('.pandaos-user-code')).toHaveText('WDJB-MJHT');
  await expect(page.locator('.pandaos-signin')).toHaveCount(1);
  await expect(page.locator('.pandaos-user-code')).toHaveCount(1);
  await expect(page.locator('[data-notice]', { hasText: 'Waiting for approval' })).toHaveCount(1);
  await expect(guideStep(page, 'local-connect').getByRole('button', { name: 'Copy code' })).toBeFocused();
  await expect(hero(page)).toContainText('Signed in as @octocat', { timeout: 10_000 });
  await expect(page.locator('.pandaos-signin')).toHaveCount(0);
  await expect.poll(() => focusedStep(page)).toEqual({ tag: 'BUTTON', key: 'copy-panda-connect', wrap: false, step: 'panda-connect' });
  await settle(page, 15);
  expect(await focusedStep(page)).toEqual({ tag: 'BUTTON', key: 'copy-panda-connect', wrap: false, step: 'panda-connect' });
  await expect(guideStep(page, 'local-connect').locator('.pandaos-detected')).toHaveText('Detected');
  await expect(guideStep(page, 'local-connect').locator('.pandaos-check')).toBeDisabled();
});
test('PandaOS step rail: a <nav> of plain tab stops; visited Walkthrough shows an X/Y badge until every step is done', async ({ page }) => {
  await start(page);
  await wizard(page).locator('[data-mode="install-remote"]').dblclick();
  await expect(stageTitle(page)).toHaveText('Configure');
  await expectPrimaryAction(page, 'Continue');
  for (const [id, value] of [['device', 'srv-01'], ['ssh-host', '203.0.113.10'], ['domain', 'boat.example.com'], ['email', 'ops@example.com']]) await fill(page, `#pandaos-${id}`, value);
  const nav = wizard(page).getByRole('navigation', { name: 'Setup steps' }), rail = (index: number) => wizard(page).locator(`.pandaos-step[data-step="${index}"]`);
  await expect(nav.getByRole('list')).toHaveAttribute('role', 'list');
  await expect(nav.getByRole('button')).toHaveCount(4);
  for (const index of [0, 1, 2, 3]) await expect(rail(index)).toHaveAttribute('tabindex', '0');
  await rail(0).focus();
  await page.keyboard.press('Tab');
  await expect(rail(1)).toBeFocused();
  await continueTo(page, 'Walkthrough');
  const badge = rail(2).locator('.pandaos-step-badge'), topCta = wizard(page).locator('.pandaos-guide-bar [data-focus-key="next-top"]');
  const boxes = wizard(page).locator('input.pandaos-check:not([disabled])'), total = await boxes.count();
  await expect(topCta).toHaveClass(/\bsecondary-button\b/);
  await expectPrimaryAction(page, 'Continue to Launch agent');
  for (const title of ['Launch agent', 'Walkthrough', 'Launch agent']) {
    if (title === 'Launch agent') await continueTo(page, 'Launch agent');
    else { await wizard(page).locator('.pandaos-actions [data-action="back"]').click(); await expect(stageTitle(page)).toHaveText(title); }
    await expect(rail(2).locator('.pandaos-step-mark')).toHaveText('3');
    await expect(badge).toHaveText(`0/${total}`);
    await expect(badge).toHaveAttribute('aria-hidden', 'true');
  }
  await expectPrimaryAction(page, 'Launch agent on server');
  await expect(rail(2)).toHaveAccessibleName(new RegExp(`Walkthrough\\s*, 0 of ${total} steps done`));
  await expect(rail(1)).toHaveAccessibleName(/Configure\s*, done/);
  await rail(2).click();
  for (const box of await boxes.all()) await box.check();
  await expect(badge).toHaveCount(0);
  await expect(topCta).toHaveClass(/\bsecondary-button\b/);
  await expectPrimaryAction(page, 'Continue to Launch agent');
  await expect(rail(2).locator('.pandaos-step-mark svg, .pandaos-step-mark .icon').first()).toBeVisible();
  await expect(rail(2)).toHaveAccessibleName(/Walkthrough\s*, done/);
});
test('PandaOS R22 320×800 reflow keeps the Settings pane and step rail within their bounds', ({ page }) => expect320Reflow(page));
test('PandaOS R23 long Configure save errors wrap and scroll by keyboard with a 0px footer shift at 540×900 @ 160%', ({ page }) => expectLongConfigureError(page));
test('PandaOS R24 540×900 at 160%: risky Review failure restores focus and long Launch errors leave the footer and prompt clear', ({ page }) => expectLaunchSizeStability(page));
test('PandaOS 540px at 160%: the rail badge, the server walkthrough, its sticky bar and Launch never scroll sideways', async ({ page }) => {
  await start(page, { scale: 1.6, width: 540, height: 900 });
  await walkTo(page, 'install-remote', 'Configure');
  for (const key of ['sshHost', 'sshUser', 'sshPort', 'domain', 'acmeEmail']) expect(await slotEm(page, key), key).toBeCloseTo(1.45, 1);
  expect(await slotEm(page, 'deviceName')).toBeCloseTo(2.8, 1);
  await expectNarrowSshLayout(page);
  await fill(page, '#pandaos-domain', 'boat.example.com');
  await expectNoOverflow(page);
  await continueTo(page, 'Walkthrough');
  await expect(wizard(page).locator('h5.pandaos-phase')).toHaveCount(4);
  await expectNoOverflow(page);
  const wizardBox = (await wizard(page).boundingBox())!, barBox = (await wizard(page).locator('.pandaos-guide-bar').boundingBox())!;
  expect(barBox.x + barBox.width).toBeLessThanOrEqual(wizardBox.x + wizardBox.width + 1);
  await continueTo(page, 'Launch agent');
  const badge = wizard(page).locator('.pandaos-step[data-step="2"] .pandaos-step-badge');
  await expect(badge).toBeVisible();
  const [badgeBox, stepBox] = [(await badge.boundingBox())!, (await wizard(page).locator('.pandaos-step[data-step="2"]').boundingBox())!];
  expect(badgeBox.x + badgeBox.width).toBeLessThanOrEqual(stepBox.x + stepBox.width + 1);
  await expectNoOverflow(page);
  expect(await page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth)).toBeLessThanOrEqual(0);
});
test('PandaOS keyboard: arrows, Home and End move through modes, profiles and the step rail', async ({ page }) => {
  await start(page);
  const modes = ['connect', 'install-remote', 'install-usb', 'boat-server'], mode = (id: string) => wizard(page).locator(`[data-mode="${id}"]`);
  await mode('connect').focus();
  for (const [key, id] of [['ArrowRight', 'install-remote'], ['ArrowRight', 'install-usb'], ['ArrowLeft', 'install-remote'], ['End', 'boat-server'], ['Home', 'connect'], ['ArrowLeft', 'boat-server'], ['ArrowRight', 'connect']]) {
    await page.keyboard.press(key);
    await expect(mode(id)).toBeFocused();
    await expect(mode(id)).toHaveAttribute('aria-checked', 'true');
    await expect(mode(id)).toHaveAttribute('tabindex', '0');
    for (const other of modes.filter(item => item !== id)) await expect(mode(other)).toHaveAttribute('aria-checked', 'false');
  }
  await continueTo(page, 'Configure');
  const profile = (id: string) => wizard(page).locator(`[data-profile="${id}"]`);
  await profile('headless').focus();
  for (const [key, id] of [['ArrowRight', 'desktop'], ['End', 'server'], ['Home', 'headless'], ['ArrowLeft', 'server'], ['ArrowDown', 'headless']]) {
    await page.keyboard.press(key);
    await expect(profile(id)).toBeFocused();
    await expect(profile(id)).toHaveAttribute('aria-checked', 'true');
  }
  const rail = (index: number) => wizard(page).locator(`.pandaos-step[data-step="${index}"]`);
  await rail(1).focus();
  for (const [key, index] of [['ArrowRight', 2], ['ArrowRight', 3], ['ArrowRight', 0], ['ArrowLeft', 3], ['Home', 0], ['End', 3]] as const) {
    await page.keyboard.press(key);
    await expect(rail(index)).toBeFocused();
  }
  await expect(rail(1)).toHaveAttribute('aria-current', 'step');
  await page.keyboard.press('Home');
  await page.keyboard.press('Enter');
  await expect(stageTitle(page)).toHaveText('Choose setup');
  await expect(stageTitle(page)).toBeFocused();
});
test('PandaOS keyboard focus stays on busy Save configuration and Test SSH reachability buttons', async ({ page }) => {
  await start(page);
  await configureRemote(page);
  for (const key of ['probe-ssh', 'save']) {
    const button = wizard(page).locator(`[data-focus-key="${key}"]`);
    await button.focus();
    const stop = await recordFocus(page);
    await page.keyboard.press('Enter');
    if (key === 'probe-ssh') await expect(pill(page)).toHaveAttribute('data-tone', 'success');
    else await expect.poll(async () => (await pandaosCalls(page, 'pandaos_save_target')).length).toBe(1);
    await expect(button).not.toHaveAttribute('aria-busy', 'true');
    await expect(button).not.toHaveAttribute('disabled', /.*/);
    expect(await activeFocusKey(page)).toBe(key);
    const log = await stop();
    expect(log.length).toBeGreaterThan(0);
    expect(log.filter(entry => entry !== key), `${key} never loses focus`).toEqual([]);
  }
  await expect(wizard(page).locator('[data-focus-key="save"]')).toHaveText('Save configuration');
  await expect(fleet(page).locator('.pandaos-target')).toHaveCount(1);
});
for (const theme of ['dark', 'light'] as const) {
  test(`PandaOS ${theme} theme: the sticky walkthrough bar is opaque, paints above scrolled steps, and steps keep scroll-margin-top`, async ({ page }) => {
    await start(page, { theme });
    await configureRemote(page, 'Walkthrough');
    const bar = wizard(page).locator('.pandaos-guide-bar');
    expect(await bar.evaluate(node => getComputedStyle(node).position)).toBe('sticky');
    const background = await bar.evaluate(node => getComputedStyle(node).backgroundColor);
    expect(background, 'opaque bar').not.toMatch(/\/\s*0?\.\d+\s*\)$|^rgba\(.*,\s*0?\.\d+\)$|^transparent$/);
    const margins = await wizard(page).locator('.pandaos-guide-step').evaluateAll(rows => rows.flatMap(row => [row, ...row.querySelectorAll('input,button,pre,summary')]).map(node => parseFloat(getComputedStyle(node).scrollMarginTop)));
    expect(margins.length).toBeGreaterThan(10);
    expect(Math.min(...margins)).toBeGreaterThanOrEqual((await bar.boundingBox())!.height);
    await guideStep(page, 'guest-images').scrollIntoViewIfNeeded();
    await expect(guideStep(page, 'preflight')).not.toBeInViewport();
    await expect(bar).toBeInViewport();
    expect(await paintsOnTop(bar), 'the bar paints above scrolled steps').toBe(true);
  });
}
test('PandaOS accessibility: progressbar meters, no code regions, phase headings, sticky Continue and live online news', async ({ page }) => {
  await start(page, { width: 1280, height: 760 }, [connectSeed('seed-1', 'workbench', { checkedSteps: ['agent-clis'] })]);
  const cardMeter = card(page, 'seed-1').locator('[role="progressbar"]');
  await expect(cardMeter).toHaveAttribute('aria-valuenow', '1');
  await expect(cardMeter).toHaveAttribute('aria-valuemax', '6');
  await expect(cardMeter).toHaveAttribute('aria-label', '1 of 6 steps done');
  await configureRemote(page, 'Walkthrough');
  await expect(wizard(page).locator('h5.pandaos-phase')).toHaveText(['Prepare', 'Install PandaOS', 'Configure server', 'Connect']);
  expect(await wizard(page).locator('.pandaos-code[role="region"], .pandaos-code [role="region"]').count()).toBe(0);
  expect(await panel(page).locator('.ds-meter:not([role="progressbar"])').count()).toBe(0);
  const starts = await wizard(page).locator('ol.pandaos-guide').evaluateAll(items => items.map(item => Number(item.getAttribute('start'))));
  expect(starts[0]).toBe(1);
  expect(starts).toEqual([...starts].sort((a, b) => a - b));
  const topContinue = wizard(page).locator('.pandaos-guide-bar [data-focus-key="next-top"]');
  await expect(topContinue).toHaveText('Continue');
  await expect(topContinue).toHaveAttribute('aria-label', 'Continue to step 4: Launch agent');
  await topContinue.click();
  await expect(stageTitle(page)).toHaveText('Launch agent');
  await expectOnlineNews(page);
});
test('PandaOS code blocks: only overflowing <pre> blocks are tab stops, each with an accessible name', async ({ page }) => {
  await start(page);
  await configureRemote(page, 'Walkthrough');
  await expect(wizard(page).locator('.pandaos-code pre').first()).toBeVisible();
  const audit = () => codeBlockAudit(page), check = () => expectCodeTabStops(page), rows = await check();
  expect(rows.some(row => row.scrolls)).toBe(true);
  expect(rows.some(row => !row.scrolls)).toBe(true);
  const wide = rows.find(row => row.scrolls)!;
  const block = wizard(page).locator('.pandaos-code', { has: page.locator(`pre[data-scroll-key="${wide.key}"]`) });
  await block.getByRole('button', { name: /^Wrap long lines/ }).click();
  await expect(block).toHaveAttribute('data-wrapped', '');
  await expect.poll(async () => { const now = (await audit()).find(row => row.key === wide.key)!; return now.scrolls ? now.tabindex === '0' : now.tabindex === null; }).toBe(true);
  await check();
});
test('PandaOS selected profile card shows a checkmark, and every unstyled list keeps role="list"', async ({ page }) => {
  await start(page, {}, [connectSeed('seed-1', 'workbench')]);
  await walkTo(page, 'install-usb', 'Configure');
  const checkFor = (id: string) => wizard(page).locator(`.pandaos-profile[data-profile="${id}"] .pandaos-mode-check`);
  await expect(wizard(page).locator('.pandaos-profile .pandaos-mode-check')).toHaveCount(1);
  await expect(checkFor('headless')).toHaveAttribute('aria-hidden', 'true');
  await wizard(page).locator('.pandaos-profile[data-profile="desktop"]').click();
  await expect(checkFor('desktop')).toBeVisible();
  await expect(checkFor('headless')).toHaveCount(0);
  const audit = () => panel(page).locator('ul, ol').evaluateAll(lists => lists.filter(list => getComputedStyle(list).listStyleType === 'none').map(list => `${list.className || list.tagName}:${list.getAttribute('role')}`));
  for (const stage of ['Configure', 'Walkthrough']) {
    if (stage === 'Walkthrough') await continueTo(page, 'Walkthrough');
    const rows = await audit();
    expect(rows.length, stage).toBeGreaterThanOrEqual(2);
    for (const row of rows) expect(row, stage).toMatch(/:list$/);
  }
  await expect(fleet(page).locator('ul.pandaos-targets')).toHaveAttribute('role', 'list');
  await expect(hero(page).locator('ul.pandaos-badges')).toHaveAttribute('role', 'list');
});
test('PandaOS turning the last access switch off (and its error) never moves the CLI chips or Back/Continue by more than 1px', async ({ page }) => {
  await startWizard(page, 'connect', 'Configure');
  const below = () => rects(page, '.pandaos-wizard .pandaos-cli, .pandaos-wizard .pandaos-actions > button');
  const before = await below();
  expect(before.length).toBeGreaterThanOrEqual(6);
  await toggleLabel(page, 'pandaConnect').click();
  await expect(wizard(page).locator('#pandaos-pandaConnect')).not.toBeChecked();
  expectNoShift(before, await below(), 'last switch off');
  await wizard(page).locator('.pandaos-actions [data-action="next"]').click();
  await expect(wizard(page).locator('#pandaos-access-error')).toHaveText('Pick a way to reach the box to continue.');
  expectNoShift(before, await below(), 'access error shown');
  await toggleLabel(page, 'pandaConnect').click();
  await expect(wizard(page).locator('#pandaos-access-error')).toHaveText('');
  expectNoShift(before, await below(), 'switch back on');
});
test('PandaOS 540px at 160%: a device-name error never moves the form rows below it by more than 1px', async ({ page }) => {
  await start(page, { scale: 1.6, width: 540, height: 900 });
  await walkTo(page, 'connect', 'Configure');
  const rows = () => rects(page, '.pandaos-wizard #pandaos-device, .pandaos-wizard .pandaos-fieldset, .pandaos-wizard .pandaos-toggle-card, .pandaos-wizard .pandaos-cli, .pandaos-wizard .pandaos-actions > button');
  const before = await rows(), error = wizard(page).locator('[data-error-for="deviceName"]');
  for (const [value, message] of [['box 1', 'The device name can’t contain spaces, quotes or shell symbols.'], ['-box', 'The device name can’t start with “-”.'],
    ['', 'Enter a device name.'], ['box_1', 'Use letters, numbers and dashes, starting with a letter or number.']]) {
    await fill(page, '#pandaos-device', value);
    await expect(error).toHaveText(message);
    const lines = await error.evaluate(node => (node.getBoundingClientRect().height / parseFloat(getComputedStyle(node).lineHeight)).toFixed(2));
    expectNoShift(before, await rows(), `540px @ 160% "${message}" (${lines} lines)`, 1, true);
  }
  await expectNoOverflow(page);
});
for (const forcedColors of ['none', 'active'] as const) test(`PandaOS R18 540×900 at 160%: sticky bar fits and phase jumps preserve focus (${forcedColors === 'active' ? 'Forced Colors' : 'dark'})`, async ({ page }) => {
  await page.emulateMedia({ forcedColors, colorScheme: 'dark' });
  await start(page, { scale: 1.6, width: 540, height: 900 });
  await configureRemote(page, 'Walkthrough');
  const bar = wizard(page).locator('.pandaos-guide-bar'), select = bar.getByRole('combobox', { name: 'Jump to phase' });
  await expect(bar.locator('nav.pandaos-phase-jumps')).toBeHidden();
  await expect(select).toBeVisible();
  await expect(select.locator('option')).toHaveText(['Prepare', 'Install PandaOS', 'Configure server', 'Connect']);
  await expectNarrowGuideBar(bar, select);
  const barHeightLimit = forcedColors === 'active' ? 98 : 96; // Allow 2px for the phase selector’s Forced Colors border.
  const barRows = () => bar.evaluate(node => [...node.children].map(child => `${child.className || child.tagName} y${Math.round(child.getBoundingClientRect().top - node.getBoundingClientRect().top)} h${Math.round(child.getBoundingClientRect().height)}`).join(', '));
  expect.soft(Math.round((await bar.boundingBox())!.height), `sticky bar height (${await barRows()})`).toBeLessThanOrEqual(barHeightLimit);
  await select.focus();
  for (const [index, name] of [[2, 'Configure server'], [3, 'Connect'], [1, 'Install PandaOS']] as const) {
    await select.selectOption(String(index));
    if (name === 'Configure server') await expectPhaseLabelFits(select);
    const heading = wizard(page).locator(`h5#pandaos-phase-${index}`);
    // A change event never moves focus (WCAG 3.2.2 On Input): the select keeps it, so arrowing through options works.
    await expect(select).toBeFocused();
    expect(await page.evaluate(() => document.activeElement?.matches('select.pandaos-phase-select'))).toBe(true);
    await expect(heading).toHaveText(name);
    await expect(heading).toBeInViewport();
    await expect.poll(async () => {
      const [barBox, headingBox] = await Promise.all([bar.boundingBox(), heading.boundingBox()]);
      return headingBox!.y >= barBox!.y + barBox!.height - 1;
    }, { message: `${name} heading clears the sticky bar` }).toBe(true);
    await expect(select).toHaveValue(String(index));
    expect.soft(Math.round((await bar.boundingBox())!.height), `sticky bar height at ${name}`).toBeLessThanOrEqual(barHeightLimit);
  }
  await expect(select).toBeFocused();
  await expectNoOverflow(page);
  await page.setViewportSize({ width: 1440, height: 940 });
  await expect(select).toBeHidden();
  await bar.getByRole('button', { name: 'Connect', exact: true }).click();
  await expect(wizard(page).locator('h5#pandaos-phase-3')).toBeFocused();
});
test('PandaOS forced colors: locked steps are GrayText and dashed, and an off switch keeps a visible knob', async ({ page }) => {
  await page.emulateMedia({ forcedColors: 'active' });
  await start(page);
  const locked = wizard(page).locator('.pandaos-step[aria-disabled="true"], .pandaos-step:disabled');
  await expect(locked).toHaveCount(3);
  if (await page.evaluate(() => matchMedia('(forced-colors: active)').matches)) {
    const look = await grayTextLook(locked.first());
    expect(look).toEqual({ gray: look.gray, color: look.gray, border: `dashed ${look.gray}` });
  }
  const shipped = await forcedStepRules(page);
  expect(shipped.some(text => /color: graytext/.test(text) && /border: 1px dashed graytext/.test(text)), shipped.join(' | ')).toBe(true);
  await chooseMode(page, 'connect');
  await expect(locked).toHaveCount(0);
  await continueTo(page, 'Configure');
  await toggleLabel(page, 'pandaConnect').click();
  const off = wizard(page).locator('.pandaos-toggle-card .ds-toggle:not(:checked)').first();
  await expect(off).toBeVisible();
  const knob = await knobLook(off);
  expect(knob.content, 'the knob is rendered').not.toBe('none');
  expect(knob.w).toBeGreaterThan(4);
  expect(knob.h).toBeGreaterThan(4);
  expect(knob.knob, 'knob colour').not.toMatch(/^(transparent|rgba\(0, 0, 0, 0\))$/);
  expect(knob.knob, 'knob differs from its track').not.toBe(knob.track);
  if (await page.evaluate(() => matchMedia('(forced-colors: active)').matches)) expect(knob.edge).toBe('solid');
});
for (const theme of ['light', 'dark'] as const) {
  test(`PandaOS ${theme} theme: unselected setup, profile and harness cards keep a visible border, stronger than a plain inner card`, async ({ page }) => {
    await start(page, { theme }, [connectSeed('seed-1', 'workbench')]);
    await chooseMode(page, 'connect');
    const report: string[] = [];
    const check = async (selector: string) => {
      const unselected = await contrastAgainstCard(page, selector, 'border');
      const plain = await contrastAgainstCard(page, '.pandaos-fleet .pandaos-target', 'border');
      const width = await page.locator(selector).first().evaluate(node => `${getComputedStyle(node).borderTopWidth} ${getComputedStyle(node).borderTopStyle}`);
      report.push(`${selector}: ${unselected.ratio.toFixed(2)}:1 (${unselected.color}) vs plain ${plain.ratio.toFixed(2)}:1`);
      expect(width, selector).toBe('1px solid');
      expect(unselected.color, selector).not.toMatch(/^(transparent|rgba\(0, 0, 0, 0\))$/);
      expect(unselected.ratio, report.at(-1)).toBeGreaterThan(plain.ratio);
      expect(unselected.ratio, report.at(-1)).toBeGreaterThanOrEqual(1.5);
    };
    await check('.pandaos-mode:not([aria-checked="true"])');
    await continueTo(page, 'Configure');
    await check('.pandaos-profile:not([aria-checked="true"])');
    await check('.pandaos-cli:not([aria-pressed="true"])');
  });
}
test('PandaOS R8 Escape cancels only the open inline confirmation (Disconnect, Remove, Discard, Launch), keeps Settings open and refocuses its trigger', async ({ page }) => {
  await start(page, {}, [connectSeed('seed-1', 'workbench')]);
  await walkTo(page, 'boat-server', 'Configure');
  await fill(page, '#pandaos-boat-url', 'https://boat.dev/api/v1');
  await wizard(page).locator('#pandaos-boat-key').fill(BOAT_KEY);
  await wizard(page).getByRole('button', { name: 'Connect boat server' }).click();
  await expect(wizard(page).getByText('boat is connected')).toBeVisible();
  const disconnect = wizard(page).locator('[data-action="boat-disconnect"]');
  await disconnect.click();
  await escapeCancels(page, wizard(page).getByRole('group', { name: 'Disconnect boat for all tasks?' }), disconnect);
  await expect(wizard(page).getByText('boat is connected')).toBeVisible();
  await escapeFleetAndHero(page);
  await expect(stageTitle(page)).toHaveText('Configure');
  await expect(wizard(page).locator('#pandaos-boat-url')).toHaveValue('https://boat.dev/api/v1');
  await continueTo(page, 'Walkthrough');
  await continueTo(page, 'Launch agent');
  await wizard(page).locator('[data-launch-mode="full"]').click();
  const launch = wizard(page).getByRole('button', { name: 'Launch setup agent' });
  await launch.click();
  await escapeCancels(page, wizard(page).locator('.pandaos-confirm--danger'), launch);
  await expect(wizard(page).locator('.pandaos-launch-footer')).not.toHaveAttribute('data-confirming', /.*/);
  await page.keyboard.press('Escape');
  await expect(dialog(page)).toBeHidden();
});
test('PandaOS R8 unsaved Configure edits survive closing Settings with Escape; discarding or saving clears the stash', async ({ page }) => {
  await startWizard(page, 'install-remote', 'Configure');
  await fill(page, '#pandaos-ssh-host', '203.0.113.77');
  await fill(page, '#pandaos-device', 'draft-box');
  const reopen = async () => {
    await page.keyboard.press('Escape');
    await expect(dialog(page)).toBeHidden();
    await openPandaOs(page);
  };
  await reopen();
  await expect(stageTitle(page)).toHaveText('Configure');
  await expect(wizard(page).locator('#pandaos-ssh-host')).toHaveValue('203.0.113.77');
  await expect(wizard(page).locator('#pandaos-device')).toHaveValue('draft-box');
  await expect(wizard(page).locator('[data-profile="server"]')).toHaveAttribute('aria-checked', 'true');
  await expect(hero(page).locator('.pandaos-topology .pandaos-node').nth(1)).toHaveText('draft-box');
  expect(await pandaosCalls(page, 'pandaos_save_target')).toHaveLength(0);
  await hero(page).getByRole('button', { name: 'New setup wizard' }).click();
  await hero(page).getByRole('button', { name: 'Start fresh' }).click();
  await expect(stageTitle(page)).toHaveText('Choose setup');
  await reopen();
  await expect(stageTitle(page)).toHaveText('Choose setup');
  await expect(wizard(page).locator('[data-mode][aria-checked="true"]')).toHaveCount(0);
  await walkTo(page, 'connect', 'Configure');
  await fill(page, '#pandaos-device', 'saved-box');
  await wizard(page).locator('[data-action="save"]').click();
  await expect(fleet(page).locator('.pandaos-target')).toHaveCount(1);
  await reopen();
  await expect(stageTitle(page)).toHaveText('Choose setup');
  await expect(fleet(page).locator('.pandaos-target-head strong')).toHaveText('saved-box');
});
test('PandaOS R8 two announcements in the same tick are joined with “·” in the one live region, never dropping the first', async ({ page }) => {
  await start(page);
  await configureRemote(page, 'Walkthrough');
  await expect(panel(page).locator('[data-region="live"]')).toContainText('Saved srv-01');
  const news = await watchLive(page);
  await page.evaluate(() => {
    const wrap = () => document.querySelector<HTMLElement>('.pandaos-guide-step[data-step-id="install"] [data-wrap]')!;
    wrap().click(); wrap().click();
  });
  await expect.poll(news).toEqual(['Long lines wrap · Long lines scroll']);
  await expect(panel(page).locator('[role="status"], [role="alert"], [aria-live]')).toHaveCount(1);
  await guideStep(page, 'install').getByRole('button', { name: /^Wrap long lines/ }).click();
  await expect.poll(news).toEqual(['Long lines wrap · Long lines scroll', 'Long lines wrap']);
});
test('PandaOS R8 forced colors: the risky-launch check keeps a visible 2px border', async ({ page }) => {
  await page.emulateMedia({ forcedColors: 'active' });
  await page.setViewportSize({ width: 1440, height: 940 });
  await startWizard(page, 'connect', 'Launch agent');
  await wizard(page).locator('[data-launch-mode="auto"]').click();
  await wizard(page).getByRole('button', { name: 'Launch setup agent' }).click();
  const group = wizard(page).getByRole('group', { name: launchQuestion('Claude Code', 'connect'), exact: true });
  await expect(group).toBeVisible();
  if (await page.evaluate(() => matchMedia('(forced-colors: active)').matches)) {
    const border = await edge(page, '.pandaos-confirm--danger');
    expect(border).toMatchObject({ style: 'solid', width: 2 });
    expect(border.color).not.toMatch(/^(transparent|rgba\(0, 0, 0, 0\))$/);
  }
  expect((await mediaRule(page, '(forced-colors:active)', '.pandaos-confirm--danger'))?.top).toBe('2px solid canvastext');
});
for (const { width, height, scale } of R9_VIEWPORTS) {
  test(`PandaOS R9 ${width}×${height} @ ${scale * 100}%, 60-character name: Replace, Disconnect, Remove, card and hero Discard, Launch confirm and the Configure error keep controls steady (<= 1px)`, async ({ page }) => {
    expect(LONG_NAME).toHaveLength(60);
    await page.setViewportSize({ width, height });
    await start(page, { scale }, [connectSeed('long-1', LONG_NAME), connectSeed('seed-2', 'lab-box')]);
    await r9ShiftTour(page);
    await expectNoOverflow(page);
  });
}
for (const theme of ['dark', 'light'] as const) {
  test(`PandaOS R9 ${theme} theme: selected segments clear 3:1 on their track; Start anyway and Remove setup stay red and clear 4.5:1, hovered or not`, async ({ page }) => {
    await start(page, { theme }, [connectSeed('seed-1', 'workbench')]);
    const segment = (where: string) => expectSegmentContrast(page, `${theme} ${where}`);
    await configureRemote(page);
    await segment('Install method');
    await wizard(page).locator('[data-step="0"]').click();
    await walkTo(page, 'connect', 'Launch agent');
    await wizard(page).locator('[data-launch-mode="auto"]').click();
    await segment('Approvals');
    const danger = (selector: string, label: string) => expectDangerInk(page, selector, `${theme} ${label}`);
    await wizard(page).getByRole('button', { name: 'Launch setup agent' }).click();
    await expect(wizard(page).getByRole('group', { name: launchQuestion('Claude Code', 'connect'), exact: true })).toBeVisible();
    await danger('.pandaos-confirm--danger [data-action="launch-confirm"]', 'Start anyway');
    await wizard(page).getByRole('group', { name: launchQuestion('Claude Code', 'connect'), exact: true }).getByRole('button', { name: 'Cancel' }).click();
    await card(page, 'seed-1').getByRole('button', { name: 'Remove workbench' }).click();
    await danger('.pandaos-card-confirm:not([inert]) [data-action="remove-confirm"]', 'Remove setup');
  });
}
test('PandaOS R10 540×900 @ 160%: Remove, card and hero Discard and risky Launch questions wrap in full (no ellipsis), 0px shift opening them or typing a 60-character name; badge dots stay on their line', async ({ page }) => {
  await start(page, { scale: 1.6, width: 540, height: 900 }, [connectSeed('long-1', LONG_NAME), connectSeed('seed-2', 'lab-box')]);
  await signInFromHero(page);
  for (const dot of await badgeDots(page)) expect.soft(dot, `badge dot beside “${dot.text}”`).toMatchObject({ sameLine: true, beside: true });
  const long = card(page, 'long-1'), remove = long.getByRole('group', { name: `Remove ${LONG_NAME}?` });
  const questionWeight = (question: Locator) => question.evaluate(node => Number(getComputedStyle(node).fontWeight));
  let removeWeight = 0, discardWeight = 0;
  await expectSteady(page, 'Remove', long.getByRole('button', { name: `Remove ${LONG_NAME}`, exact: true }), remove, { whileOpen: async () => {
    expect(await expectFullText(remove.locator('.pandaos-confirm-q'), `Remove ${LONG_NAME}?`, 'Remove question')).toBeGreaterThanOrEqual(2);
    removeWeight = await questionWeight(remove.locator('.pandaos-confirm-q'));
    await expectFullText(long.locator('#pandaos-remove-note-long-1'), 'Only this saved entry is removed; the box and keys stay.', 'Remove note');
  } });
  await walkTo(page, 'connect', 'Configure');
  await expectSteadyTyping(page, wizard(page).locator('#pandaos-device'), LONG_NAME);
  const heroAsk = hero(page).getByRole('group', { name: /^Discard unsaved changes to .+ and start a new setup\?$/ });
  await expectSteady(page, 'hero Discard', hero(page).getByRole('button', { name: 'New setup wizard' }), heroAsk, { answer: 'Keep editing',
    whileOpen: async () => {
      const question = heroAsk.locator('.pandaos-confirm-q');
      await expectFullText(question, new RegExp(`^Discard unsaved changes to ${LONG_NAME} and start a new setup\\?$`), 'hero Discard question');
      discardWeight = await questionWeight(question);
    } });
  const cardAsk = cardDiscard(long, 'launch', LONG_NAME);
  await expectSteady(page, 'card Discard', long.getByRole('button', { name: `Launch agent: ${LONG_NAME}` }), cardAsk, { answer: 'Keep editing', grows: long,
    whileOpen: async () => expect(await expectFullText(long.locator('#pandaos-discard-question'), new RegExp(`and launch ${LONG_NAME} \\(.+\\)\\?$`), 'card Discard question')).toBeGreaterThanOrEqual(2) });
  await continueTo(page, 'Walkthrough');
  await continueTo(page, 'Launch agent');
  await wizard(page).locator('[data-launch-mode="full"]').click();
  const launchAsk = wizard(page).getByRole('group', { name: launchQuestion('Claude Code', 'full'), exact: true });
  await expectSteady(page, 'Launch confirm', wizard(page).getByRole('button', { name: 'Launch setup agent' }), launchAsk, { whileOpen: async () => {
    const question = launchAsk.locator('#pandaos-launch-confirm-q');
    await expectFullText(question, launchQuestion('Claude Code', 'full'), 'Launch question');
    const weight = await questionWeight(question);
    expect(weight).toBeGreaterThanOrEqual(500);
    expect([removeWeight, discardWeight]).toEqual([weight, weight]);
  } });
  await expectNoOverflow(page);
});
test('PandaOS R10 900×800 @ 125%: the launch footer leaves no dead band under the prompt disclosure (<= 24px)', async ({ page }) => {
  await start(page, { scale: 1.25, width: 900, height: 800 });
  await configureRemote(page, 'Launch agent');
  await expectSettingsNav(page, false);
  const gap = await launchFooterGap(page);
  expect(gap).toBeGreaterThanOrEqual(0);
  expect(gap).toBeLessThanOrEqual(24);
});
test('PandaOS forced colors (dark): the primary action stands out and the Codex logo keeps a light backplate', async ({ page }) => {
  await page.emulateMedia({ forcedColors: 'active', colorScheme: 'dark' });
  await page.setViewportSize({ width: 1280, height: 800 });
  await startWizard(page, 'connect', 'Launch agent');
  await wizard(page).locator('[data-action="toggle-harnesses"]').click();
  const logo = wizard(page).locator('[data-harness="codex"] img.provider-logo');
  await expect(logo).toBeVisible();
  if (await page.evaluate(() => matchMedia('(forced-colors: active)').matches)) {
    await expectForcedColorsSettings(page);
    const background = (button: Locator) => button.evaluate(node => getComputedStyle(node).backgroundColor);
    const primary = wizard(page).locator('.pandaos-launch-main .primary-button');
    const secondary = wizard(page).locator('.pandaos-launch-main [data-action="review-in-chat"]');
    expect(await background(primary)).not.toBe(await background(secondary));
    const { color, rgb, ratio } = await contrastAgainstCard(page, '.pandaos-wizard [data-harness="codex"] img.provider-logo', 'background');
    expect(color, 'an opaque backplate').toMatch(/^rgba?\(\d+, \d+, \d+(, 1)?\)$/);
    expect(Math.min(...rgb), `light backplate ${color}`).toBeGreaterThanOrEqual(200);
    expect(ratio, `backplate vs dark Canvas ${ratio.toFixed(2)}:1`).toBeGreaterThanOrEqual(3);
  }
  expect(await mediaRule(page, '(forced-colors:active)', '.pandaos img.provider-logo')).toMatchObject({ background: 'rgb(255, 255, 255)' });
  expect(await mediaRule(page, '(forced-colors:active)', 'html[data-theme] .pandaos .primary-button:not(:disabled):not([aria-disabled="true"])'))
    .toMatchObject({ background: 'highlight', color: 'highlighttext' });
  expect(await mediaRule(page, '(forced-colors:active)', 'html[data-theme] .pandaos .secondary-button'))
    .toMatchObject({ background: 'buttonface', color: 'buttontext' });
});
for (const { width, height, scale } of [{ width: 1440, height: 900, scale: 1 }, { width: 540, height: 900, scale: 1.6 }]) {
  test(`PandaOS R11 ${width}×${height} @ ${scale * 100}%: card Remove and Discard keep the head visible, ask one question, sit centred in the card with no seam or void, 0px shift`, async ({ page }) => {
    const label = `${width}px`;
    await page.setViewportSize({ width, height });
    await start(page, { scale }, [connectSeed('long-1', LONG_NAME), connectSeed('seed-2', 'lab-box')]);
    const long = card(page, 'long-1'), remove = long.getByRole('group', { name: `Remove ${LONG_NAME}?` });
    await expectSteady(page, `${label} Remove`, long.getByRole('button', { name: `Remove ${LONG_NAME}`, exact: true }), remove, { whileOpen: async () => {
      await expectTightCardConfirm(long, `${label} Remove`);
      await expect(remove).toHaveAttribute('aria-describedby', 'pandaos-remove-note-long-1');
    } });
    await walkTo(page, 'connect', 'Configure');
    await fill(page, '#pandaos-device', 'draft-1');
    const discard = cardDiscard(long, 'launch', LONG_NAME);
    await expectSteady(page, `${label} card Discard`, long.getByRole('button', { name: `Launch agent: ${LONG_NAME}` }), discard, { answer: 'Keep editing',
      whileOpen: async () => {
        await expectSingleDiscardQuestion(long);
        await expect(discard).toHaveAttribute('aria-labelledby', 'pandaos-discard-question');
        await expectTightCardConfirm(long, `${label} Discard`);
      } });
    await expectNoOverflow(page);
  });
}
test('PandaOS R18 540×900 @ 160%: Discard shows both 60-character names in full and moves the next card 0px', async ({ page }) => {
  const renamed = LONG_NAME.replace('workbench', 'draftcard'), other = LONG_NAME.replace(/01$/, '02');
  expect([renamed.length, other.length]).toEqual([60, 60]);
  await start(page, { scale: 1.6, width: 540, height: 900 }, [connectSeed('long-1', LONG_NAME), connectSeed('long-2', other)]);
  const draft = card(page, 'long-1'), next = card(page, 'long-2');
  await draft.getByRole('button', { name: `Open in wizard: ${LONG_NAME}` }).click();
  await fill(page, '#pandaos-device', renamed);
  const discard = cardDiscard(draft, 'launch', LONG_NAME);
  const nextTop = async () => (await rects(page, '[data-target="long-2"]', '.pandaos'))[0].y;
  const before = await nextTop();
  await draft.getByRole('button', { name: `Launch agent: ${LONG_NAME}` }).click();
  await expect(discard).toBeVisible();
  await expectSingleDiscardQuestion(draft);
  await expectFullText(draft.locator('#pandaos-discard-question'), `Discard unsaved changes to ${renamed} and launch ${LONG_NAME}?`, 'two-name Discard');
  const look = await expectTightCardConfirm(draft, '540px two-name Discard');
  expect(look.nextTop, 'the next card is measured').not.toBeNull();
  expect(look.cardBottom, 'zero overlap onto the next card').toBeLessThanOrEqual(look.nextTop!);
  expect(look.background).toBe('rgba(0, 0, 0, 0)');
  expect(look.noteToButtons).toBeLessThanOrEqual(16);
  expect(await nextTop() - before, 'next card vertical displacement in px').toBe(0);
  await expect(next.locator('.pandaos-target-head strong')).toHaveText(other);
  for (const [box, label] of [[draft, 'draft title'], [next, 'next title']] as const) await expectTitleLineHeight(box, `540px ${label}`);
  await expectNoOverflow(page);
});
for (const { width, height, scale } of [{ width: 1440, height: 900, scale: 1 }, { width: 900, height: 800, scale: 1.25 }]) {
  test(`PandaOS R14 ${width}×${height} @ ${scale * 100}%: boat Configure sets Connect boat server beside the API key box, Continue the one primary CTA`, async ({ page }) => {
    await start(page, { width, height, scale });
    await walkTo(page, 'boat-server', 'Configure', () => fill(page, '#pandaos-boat-url', 'https://api.boat.example.com/api/v1'));
    await expectBoatKeyRow(page, `${width}px`);
  });
}
test('PandaOS R14 900×800 @ 125%: the SSH grid sits tight above Install method (<= 34px) and a field blur moves nothing', async ({ page }) => {
  await start(page, { width: 900, height: 800, scale: 1.25 });
  await configureRemote(page);
  const gap = await sshToMethodGap(page);
  expect(gap, `SSH inputs to Install method: ${gap.toFixed(1)}px`).toBeLessThanOrEqual(34);
  const layout = () => rects(page, '.pandaos-ssh-grid input, .pandaos-wizard [data-seg="installMethod"], .pandaos-wizard [data-action="probe-ssh"]');
  const before = await layout();
  await fill(page, '#pandaos-ssh-port', '70000');
  await expect(wizard(page).locator('#pandaos-ssh-port')).toHaveAttribute('aria-invalid', 'true');
  expectNoShift(before, await layout(), '900px @ 125% SSH blur', 0.5);
});
test('PandaOS 1440px boat confirmations wrap long Replace text, use medium-weight questions and leave Back and Continue in place', ({ page }) => expectBoatConfirmLayout(page));
for (const [width, height, scale] of [[540, 900, 1.6], [900, 760, 1.25], [1440, 900, 1]] as const) {
  test(`PandaOS R17 URL validation moves the key 0px at ${width}×${height} @ ${scale * 100}%`, ({ page }) => expectBoatErrorPosition(page, width, height, scale));
}
for (const [mode, field, action, unreachable, refused, failure] of [
  ['install-remote', 'ssh-host', 'probe-ssh', 'unreachable.test', '169.254.169.254', 'did not answer'],
  ['boat-server', 'boat-url', 'probe-boat', 'https://unreachable.test/', 'https://[fd00:ec2::254]/', 'Could not reach the boat API'],
] as const) {
  test(`PandaOS ${mode} probes refuse metadata addresses and keep the Configure footer 0px steady at 540×900 @ 160%`, async ({ page }) => {
    await start(page, { width: 540, height: 900, scale: 1.6 });
    await walkTo(page, mode, 'Configure');
    const probe = wizard(page).locator(`button[data-action="${action}"]`);
    // Measure relative to the wizard so scrolling a probe into view cannot look like a layout shift.
    const footerTop = async () => (await rects(page, '.pandaos-configure-footer', '.pandaos-wizard'))[0].y;
    for (const [value, message] of [[unreachable, failure], [refused, 'refused an unsafe destination address']]) {
      await fill(page, `#pandaos-${field}`, value);
      await probe.scrollIntoViewIfNeeded();
      const before = await footerTop();
      await probe.click();
      await expectPill(page, 'danger', message);
      expect(Math.abs(await footerTop() - before), value).toBe(0);
    }
  });
}
test('PandaOS Forced Colors keeps the phase selector border and command focus ring visible at 540×900 @ 160%', async ({ page, browserName }) => {
  await page.emulateMedia({ forcedColors: 'active', colorScheme: 'dark' });
  await start(page, { width: 540, height: 900, scale: 1.6 });
  await configureRemote(page, 'Walkthrough');
  const phase = wizard(page).locator('select.pandaos-phase-select');
  await expect(phase).toBeVisible();
  expect(await page.evaluate(() => matchMedia('(forced-colors: active)').matches)).toBe(true);
  expect(await phase.evaluate(select => parseFloat(getComputedStyle(select).borderTopWidth))).toBeGreaterThanOrEqual(1);
  const block = wizard(page).locator('.pandaos-guide-step .pandaos-code').first(), pre = block.locator('pre');
  await expect(pre).toHaveAttribute('tabindex', '0');
  await block.getByRole('button', { name: /^Copy / }).focus();
  await page.keyboard.press(browserName === 'webkit' ? 'Alt+Tab' : 'Tab');
  await expect(pre).toBeFocused();
  const ring = await pre.evaluate(node => {
    const style = getComputedStyle(node), offset = parseFloat(style.outlineOffset);
    const box = node.getBoundingClientRect(), frame = node.closest('.pandaos-code')!.getBoundingClientRect();
    const outset = offset + parseFloat(style.outlineWidth);
    return { style: style.outlineStyle, offset, inset: {
      left: box.left - outset - frame.left, top: box.top - outset - frame.top,
      right: frame.right - box.right - outset, bottom: frame.bottom - box.bottom - outset,
    } };
  });
  expect(ring.style).not.toBe('none');
  expect(ring.offset).toBeLessThanOrEqual(-2);
  for (const [side, inset] of Object.entries(ring.inset)) expect(inset, side).toBeGreaterThan(0);
});
test('PandaOS R18 the scroll mask follows the command scroll position and clears in Forced Colors', ({ page }) => expectCodeScrollMask(page));
test('PandaOS forced colors distinguish harness focus from selection and keep the PandaOS tab highlighted', ({ page }) => expectForcedColorFocus(page));
test('PandaOS R17 Choose has one primary action and desktop Discard wraps without shifting controls', ({ page }) => expectDesktopDiscardAndPrimary(page));
for (const kind of ['checklist', 'boat'] as const) {
  test(`PandaOS R21 ${kind} async error is readable and shifts the layout 0px at 540×900 @ 160%`, async ({ page, browserName }) => {
    const checklist = kind === 'checklist', refusal = 'Boat connection refused. Check the API URL and try again.';
    if (checklist) await holdSaves(page);
    else await mockPandaOs(page, 'cloud_connect', `if (args.provider === 'boat') throw new Error(${JSON.stringify(refusal)});`, 'preview');
    await start(page, { width: 540, height: 900, scale: 1.6 }, checklist ? [serverSeed('srv-1', 'srv-01', '203.0.113.10')] : []);
    const setup = wizard(page), top = () => setup.locator(checklist ? '.pandaos-guide-bar' : '.pandaos-configure-footer').evaluate(node => node.getBoundingClientRect().top);
    const error = setup.locator(checklist ? '.pandaos-walkthrough-error' : '.pandaos-boat-error');
    if (checklist) await openSavedWalkthrough(page, 'srv-1', 'srv-01');
    else await walkTo(page, 'boat-server', 'Configure', async () => {
      await fill(page, '#pandaos-boat-url', 'https://api.boat.example.com/api/v1');
      await fill(page, '#pandaos-boat-key', BOAT_KEY);
    });
    const trigger = checklist ? setup.locator('#pandaos-check-preflight') : setup.getByRole('button', { name: 'Connect boat server' });
    const release = checklist ? await gateSaves(page) : undefined;
    await trigger.scrollIntoViewIfNeeded();
    const before = await top();
    if (release) {
      await trigger.check();
      await expect.poll(() => pandaosCalls(page, 'pandaos_save_target')).toHaveLength(1);
      await release('Checklist write rejected.');
    } else await trigger.click();
    await expect(error).toContainText(checklist ? 'Couldn’t save progress: Checklist write rejected.' : refusal);
    const after = await top(), shift = Math.abs(after - before);
    console.log(`${browserName} ${kind} top ${before}px → ${after}px (shift ${shift}px)`);
    expect(shift).toBe(0);
    if (!checklist) await error.evaluate(el => el.scrollIntoView({ block: 'center' }));
    await expectUnclipped(error);
    if (checklist) await expectUnclipped(error.getByRole('button', { name: 'Retry save', exact: true }));
  });
}
