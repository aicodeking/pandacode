import { expect, test, type Page } from '@playwright/test';
import { approval, computerUiArmed, handoff, openComputerApp, openComputerSettings, settings } from './computer-use-helpers';

const busy = (page: Page, value = true) => page.evaluate(v => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Codex', busy: v }), value);
const chip = (page: Page) => page.getByRole('group', { name: 'Computer use' });
/** Focus never drops to <body>: it lands on a visible control. */
const focusIsVisible = (page: Page) => page.evaluate(() => {
  const active = document.activeElement as HTMLElement | null;
  return Boolean(active && active !== document.body && active.checkVisibility());
});

test('a computer use UI chunk that fails to load says so', async ({ page }) => {
  await page.route(/\/src\/computer-ui\.ts/, route => route.abort());
  await page.goto('/');
  // Computer use is off in the preview: the first approval loads the chunk, which fails.
  await computerUiArmed(page);
  await page.evaluate(() => (window as any).__previewComputerApproval({ app: 'Notes' }));
  await expect(page.getByText('Computer use couldn’t load. Restart PandaCode to answer computer use requests.')).toBeVisible({ timeout: 20_000 });
});

test('the chip and its dot stay still under reduced motion, and the dot pauses while the window is inactive', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await openComputerApp(page);
  await page.evaluate(() => (window as any).__previewComputerBusy({ app: 'Safari', agent: 'Claude Code', busy: true }));
  const dot = chip(page).locator('.computer-handoff-chip-dot');
  await expect(page.locator('.computer-busy')).toHaveCSS('animation-name', 'none');
  await expect(dot).toHaveCSS('animation-name', 'none');

  await page.emulateMedia({ reducedMotion: 'no-preference' });
  await expect(dot).not.toHaveCSS('animation-name', 'none');
  await expect(dot).toHaveCSS('animation-play-state', 'running');
  // scenes/page-state.ts sets it while the document is hidden; the infinite pulse holds its frame (motion.css).
  await page.evaluate(() => { document.documentElement.dataset.windowInactive = ''; });
  await expect(dot).toHaveCSS('animation-play-state', 'paused');
});

test('in Settings, keyboard Take over, Let agents back in and Stop keep focus on a visible control', async ({ page }) => {
  await openComputerSettings(page);
  await busy(page);
  const takeOver = chip(page).getByRole('button', { name: 'Take over: Codex is using Safari' });
  await takeOver.focus();
  await page.keyboard.press('Enter');
  const handBack = chip(page).getByRole('button', { name: 'Let agents back in to Safari' });
  await expect(handBack).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(chip(page)).toBeHidden();
  // The composer is hidden in Settings: focus goes to the current section's tab, never <body>.
  await expect(settings(page).getByRole('tab', { name: 'Tools', exact: true })).toBeFocused();

  await busy(page);
  const stop = chip(page).getByRole('button', { name: 'Stop: Codex is using Safari' });
  await stop.focus();
  await page.keyboard.press('Enter');
  await expect.poll(() => focusIsVisible(page)).toBe(true);
  await expect(settings(page).getByRole('tab', { name: 'Tools', exact: true })).toBeFocused();
});

test('the held chip’s dot is steady; the busy one pulses', async ({ page }) => {
  await openComputerApp(page);
  await busy(page);
  const dot = chip(page).locator('.computer-handoff-chip-dot');
  await expect(dot).not.toHaveCSS('animation-name', 'none');
  await chip(page).getByRole('button', { name: 'Take over: Codex is using Safari' }).click();
  await expect(chip(page).locator('.computer-busy-text')).toHaveText('You have control of \u2068Safari\u2069');
  await expect(dot).toHaveCSS('animation-name', 'none');
});

test('a Not done computer result is tallied as not done, never denied', async ({ page }) => {
  await openComputerApp(page);
  const html = await page.evaluate(async () => {
    const { summarizeTools } = await import('/src/tool-trace-summary.ts' as string);
    const failed = (output: string) => ({ name: 'mcp__pandacode__pandacode_computer_handoff', input: '{"reason":"Sign in"}', status: 'failed', output });
    return [summarizeTools([failed('Not done: user did not finish the step.')]), summarizeTools([failed('Denied: no.'), failed('Not done: user stopped.')])];
  });
  expect(html).toEqual(["Didn't finish 1 call", 'Denied 1 call · 1 not done']);
});

test('a Not done computer row has a neutral stop look, not the refused shield', async ({ page }) => {
  await openComputerApp(page);
  const rows = await page.evaluate(async () => {
    const { describeTool, traceIcon } = await import('/src/tool-trace.ts' as string);
    const failed = (output: string) => describeTool({ name: 'mcp__pandacode__pandacode_computer_handoff', input: '{"reason":"Sign in"}', status: 'failed', output });
    return [failed('Not done: user stopped.'), failed('Refused: Safari is a terminal app.')].map(trace => ({ icon: traceIcon(trace), blocked: Boolean(trace.blocked), verb: trace.verb }));
  });
  expect(rows[0]).toEqual({ icon: 'stop', blocked: false, verb: 'Stopped:' });
  expect(rows[1]).toMatchObject({ icon: 'shield', blocked: true });
});

test('the Isolate agents hint shows only while native reports isolation active, and never for a VM command', async ({ page }) => {
  await openComputerApp(page);
  const render = () => page.evaluate(async () => {
    const { toolPreview } = await import('/src/tool-trace-cards.ts' as string);
    const output = 'ls: /Users/you/Documents: Operation not permitted\nExit code 1';
    return {
      local: toolPreview({ name: 'Bash', status: 'failed', input: JSON.stringify({ command: 'ls ~/Documents' }), output }),
      vm: toolPreview({ name: 'mcp__pandacode__pandacode_vm_exec', status: 'failed', input: JSON.stringify({ command: 'ls ~/Documents' }), output }),
    };
  });
  const HINT = 'tool-trace-isolation-hint';
  expect((await render()).local).not.toContain(HINT);
  await page.evaluate(() => (window as any).__previewComputerStatus({ isolateAgents: true }));
  await expect.poll(async () => (await render()).local).toContain(HINT);
  expect((await render()).vm).not.toContain(HINT);
  await page.evaluate(() => (window as any).__previewComputerStatus({ isolateAgents: false }));
  await expect.poll(async () => (await render()).local).not.toContain(HINT);
});

test('a long stated reason is cut on screen but given whole to assistive tech in approval; handoff shows a short reason', async ({ page }) => {
  await openComputerApp(page);
  const long = `Open the quarterly report and copy ${'every total '.repeat(15)}into the summary`;
  await page.evaluate(purpose => (window as any).__previewComputerApproval({ app: 'Notes', purpose }), long);
  const dialog = approval(page);
  const purpose = dialog.locator('.computer-approval-purpose');
  await expect(purpose).toHaveAttribute('data-tip', long);
  await expect(purpose.locator('q')).toHaveAttribute('aria-hidden', 'true');
  await expect(dialog).toHaveAccessibleDescription(new RegExp(`^Its stated reason: .?${long}.? It can read windows`));
  // Escape is ignored for the first 400 ms; Deny takes focus once the guard is over.
  await expect(dialog.getByRole('button', { name: 'Deny' })).toBeFocused();
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();

  await page.evaluate(() => (window as any).__previewComputerHandoff({ reason: 'Sign in to your bank' }));
  await expect(handoff(page).locator('#computer-handoff-reason')).toHaveText('Its stated reason: Sign in to your bank');
  await expect(handoff(page)).toHaveAccessibleDescription(/^Its stated reason: .?Sign in to your bank/);
});

test('Isolate agents names Downloads and warns about a protected project before it is turned on', async ({ page }) => {
  await openComputerApp(page);
  await page.evaluate(async () => (await import('/src/bridge.ts' as string)).call('add_project', { path: '/Users/you/Downloads/inbox' }));
  await page.keyboard.press('Meta+,');
  await settings(page).getByRole('tab', { name: 'Tools', exact: true }).click();
  await settings(page).getByRole('tab', { name: 'Computer use', exact: true }).click();
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  await expect(panel.getByRole('switch', { name: 'Isolate agents from PandaCode’s permissions' })).not.toBeChecked();
  await expect(panel).toContainText('macOS then blocks them and PandaCode’s Git view from ~/Documents, ~/Desktop and ~/Downloads.');
  await expect(panel.locator('.computer-isolate-projects')).toHaveText('Turning this on would stop agents in inbox from reading its folder. Move it out of ~/Documents, ~/Desktop or ~/Downloads first.');
  // Computer use alone isolates unattended work too, so its row warns about the same project.
  await expect(panel.locator('.computer-forced-projects')).toHaveText('Turning this on would stop isolated work from opening inbox. Move it out of ~/Documents, ~/Desktop or ~/Downloads first.');
  // Isolate agents on already covers every agent: one warning, not two.
  await panel.getByRole('switch', { name: 'Isolate agents from PandaCode’s permissions' }).click();
  await expect(panel.locator('.computer-isolate-projects')).toBeVisible();
  await expect(panel.locator('.computer-forced-projects')).toHaveCount(0);
});

test('the computer use switch says runs not started at this Mac run isolated', async ({ page }) => {
  await openComputerSettings(page);
  const panel = settings(page).getByRole('tabpanel', { name: 'Computer use', exact: true });
  await expect(panel.locator('.computer-forced-isolation')).toHaveText('While it’s on, work from schedules, bots, Connect, web tabs, agents and board Start runs isolated. Board Start counts because a task’s text may not be yours. Isolated work can’t open ~/Documents, ~/Desktop or ~/Downloads.');
  await expect(panel.locator('.computer-forced-isolation')).toBeVisible();
});
