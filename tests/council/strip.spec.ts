import { expect, test, type Page } from '@playwright/test';
import { button, calls, composerSettled, disclosure, open, option, panel, settle, strip, toggle } from './helpers';

// The first paint can be slow on a busy machine; what is under test is what happens after it.
test.setTimeout(60_000);

// Keep the Council describe so the WebKit config's title grep can select every Council test.
test.describe('Council', () => {
for (const [kind, state, score, extra] of [
  ['', 'Round 2 of 10 · reviewing', '9.2 / 9.5 so far', ''],
  ['fixing', 'Round 1 of 10 · fixing', '8.3 / 9.5', ''],
  ['asking', 'Needs you', '8.3 / 9.5', 'actions'],
  ['passed', 'Passed at 9.5', '9.5 / 9.5', 'dismiss'],
  ['accepted', 'Accepted at 8.3', '8.3 / 9.5', 'dismiss'],
  ['limit', 'Stopped at round limit (2 of 2)', '8.7 / 9.5', 'raise'],
  ['finished', 'Finished below target', '8.3 / 9.5', 'hint'],
] as const) {
  test(`the strip in the prompt box reads ${kind || 'reviewing'}`, async ({ page }) => {
    await open(page, `/?council=${kind}`);
    await expect(strip(page)).toHaveAccessibleName('Council');
    await expect(strip(page).locator('.council-strip-state')).toHaveText(state);
    await expect(strip(page).locator('.council-strip-score')).toHaveText(score);
    // Inside the prompt box, above the input.
    expect(await strip(page).evaluate(node => Boolean(node.closest('#composer')) && Boolean(node.compareDocumentPosition(document.querySelector('#prompt')!) & Node.DOCUMENT_POSITION_FOLLOWING))).toBe(true);
    await expect(strip(page).getByRole('button', { name: 'Keep fixing' })).toHaveCount(extra === 'actions' ? 1 : 0);
    await expect(strip(page).getByRole('button', { name: 'Raise max rounds' })).toHaveCount(extra === 'raise' ? 1 : 0);
    await expect(strip(page).getByRole('button', { name: 'Dismiss Council result' })).toHaveCount(extra === 'dismiss' || extra === 'raise' || extra === 'hint' ? 1 : 0);
    if (extra === 'hint') await expect(strip(page).locator('.council-strip-hint')).toHaveText('Send a message to continue, or lower the target.');
    // Collapsed by default; never a card in the thread.
    await expect(disclosure(page)).toHaveAttribute('aria-expanded', 'false');
    await expect(page.locator('.council-card')).toHaveCount(0);
  });
}

test('no strip while Council is off, or on with no round yet', async ({ page }) => {
  await open(page, '/');
  await expect(strip(page)).toHaveCount(0);
  await button(page).click(); await toggle(page).click();
  await expect(button(page)).toHaveAttribute('data-on', '');
  await expect(strip(page)).toHaveCount(0);
});

test('a stopped team: the strip says how to continue', async ({ page }) => {
  await open(page, '/?council');
  await page.locator('#agents-toggle').click();
  await page.locator('.architect-panel').getByRole('button', { name: 'Stop team' }).click();
  await page.keyboard.press('Escape');
  await expect(strip(page).locator('.council-strip-state')).toHaveText(/^Stopped · round 2 of 10/);
  await expect(strip(page).locator('.council-strip-hint')).toHaveText('Send a message to continue.');
});

test('expand and collapse: the reviewers of the latest scored round, remembered per thread', async ({ page }) => {
  await open(page, '/?council=fixing');
  const rows = strip(page).locator('.council-row');
  await expect(rows).toHaveCount(0);
  await disclosure(page).click();
  await expect(disclosure(page)).toHaveAttribute('aria-expanded', 'true');
  await expect(rows).toHaveCount(3);
  await expect(rows.first()).toHaveAccessibleName('Correctness: 8.3, below target. Open reviewer');
  await expect(rows.locator('.council-row-score')).toHaveText(['8.3', '9.1', '8.8']);
  await page.locator('.sidebar').getByText('Refine the navigation').click();
  await expect(strip(page)).toHaveCount(0);
  await page.locator('.sidebar').getByText('Make search feel instant').click();
  await expect(rows).toHaveCount(3);
  await disclosure(page).click();
  await expect(rows).toHaveCount(0);
});

test('a running round shows a pulse; a settled cycle reads first → final', async ({ page }) => {
  await open(page, '/?council');
  await disclosure(page).click();
  await expect(strip(page).locator('.council-row').nth(2).locator('.council-pulse')).toHaveCount(1);
  await open(page, '/?council=passed');
  await disclosure(page).click();
  await expect(strip(page).locator('.council-row').first().locator('.council-first')).toHaveText('8.3 → ');
});

test('clicking a reviewer row opens that reviewer, like a worker row', async ({ page }) => {
  await open(page, '/?council=fixing');
  await disclosure(page).click();
  await strip(page).locator('.council-row').filter({ hasText: 'Security' }).click();
  await expect(page.locator('.architect-worker-meta strong')).toHaveText('Security');
  await expect(page.locator('.architect-panel').getByRole('button', { name: 'Back to workers', exact: true })).toBeFocused();
});

test('asking: Keep fixing sends once, the strip reads fixing at once, and focus lands on the strip', async ({ page }) => {
  await open(page, '/?council=asking');
  await strip(page).getByRole('button', { name: 'Keep fixing' }).click();
  await expect(strip(page).locator('.council-strip-state')).toHaveText('Round 1 of 10 · fixing');
  await expect(strip(page).getByRole('button', { name: 'Keep fixing' })).toHaveCount(0);
  await expect.poll(() => page.evaluate(() => (window as any).__councilStarts ?? [])).toEqual(['Keep fixing until every reviewer reaches the target.']);
  await expect(disclosure(page)).toBeFocused();
});

test('asking: Accept and finish, then the settled strip can be dismissed until the next cycle', async ({ page }) => {
  await open(page, '/?council=asking');
  await strip(page).getByRole('button', { name: 'Accept and finish' }).click();
  await expect(strip(page).locator('.council-strip-state')).toHaveText('Accepted at 8.3');
  await expect(page.locator('#composer-live')).toContainText('Council: Accepted at 8.3');
  await strip(page).getByRole('button', { name: 'Dismiss Council result' }).click();
  await expect(strip(page)).toHaveCount(0);
  await expect(page.getByRole('textbox', { name: 'Message your coding agent' })).toBeFocused();
  // Still dismissed after the composer draws again (another thread and back).
  await page.locator('.sidebar').getByText('Refine the navigation').click();
  await page.locator('.sidebar').getByText('Make search feel instant').click();
  await expect(button(page)).toBeVisible();
  await expect(strip(page)).toHaveCount(0);
});

test('an action that fails: all three busy while it runs, then its failure in the strip and focus back on it', async ({ page }) => {
  await open(page, '/?council=asking', { architect_council_accept: 'Native refused.' }, 0, '', { architect_council_accept: 800 });
  const accept = strip(page).getByRole('button', { name: 'Accept and finish' });
  await accept.focus(); await page.keyboard.press('Enter');
  for (const name of ['Keep fixing', 'Lower target', 'Accept and finish']) await expect(strip(page).getByRole('button', { name })).toHaveAttribute('aria-disabled', 'true');
  await expect(strip(page).getByRole('alert')).toHaveText('Accept and finish did not go through: Native refused.');
  await expect(accept).toBeFocused();
  await expect(strip(page).getByRole('button', { name: 'Keep fixing' })).not.toHaveAttribute('aria-disabled', 'true');
});

test('Lower target and Raise max rounds open the compact panel from the strip', async ({ page }) => {
  await open(page, '/?council=asking');
  const lower = strip(page).getByRole('button', { name: 'Lower target' });
  await lower.click();
  await expect(panel(page)).toHaveAccessibleName('Lower target');
  await expect(lower).toHaveAttribute('aria-expanded', 'true');
  await expect(panel(page).locator('[data-field="target"] > button:visible')).toHaveText(['7.0', '8.0', '8.5', '9.0']);
  // Lowering to a value still above the lowest keeps focus in the panel.
  await expect(option(page, 'target', '9.0')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect.poll(() => calls(page).then(list => list.at(-1)?.target)).toBe(9);
  await expect(option(page, 'target', '8.5')).toBeFocused();
  // Lowering to the lowest passes: the control goes, the panel closes and focus goes to the prompt.
  await page.keyboard.press('ArrowLeft'); await page.keyboard.press('ArrowLeft'); await page.keyboard.press('Enter');
  await expect(strip(page).locator('.council-strip-state')).toHaveText(/^Passed at 8.3/);
  await expect(panel(page)).toHaveCount(0);
  await expect(page.getByRole('textbox', { name: 'Message your coding agent' })).toBeFocused();
  await open(page, '/?council=limit');
  await strip(page).getByRole('button', { name: 'Raise max rounds' }).click();
  await expect(panel(page)).toHaveAccessibleName('Raise max rounds');
  await expect(panel(page).locator('#council-maxRounds')).toHaveText('2 of 2 rounds used');
  await expect(option(page, 'maxRounds', '10')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(strip(page).locator('.council-strip-state')).toHaveText('Round 2 of 10 · fixing');
});

test('at the minimum target there is no empty Lower target picker and acceptance keeps focus', async ({ page }) => {
  await page.route('**/src/preview-architect.ts*', async route => {
    const response = await route.fetch();
    await route.fulfill({ response, body: (await response.text()).replace('target: 9.5, maxRounds:', 'target: 7, maxRounds:') });
  });
  await open(page, '/?council=asking');
  await composerSettled(page);
  await expect(strip(page).getByRole('button', { name: 'Lower target' })).toHaveCount(0);
  await expect(strip(page).getByRole('button', { name: 'Keep fixing' })).toBeEnabled();
  await strip(page).getByRole('button', { name: 'Accept and finish' }).click();
  await expect(disclosure(page)).toBeFocused();
  await expect(panel(page)).toHaveCount(0);
});

for (const used of [25, 30]) test(`at ${used} used rounds there is no empty Raise max rounds picker`, async ({ page }) => {
  await open(page, '/?council=limit');
  await composerSettled(page);
  await page.evaluate(used => (window as any).__councilSeat({ round: 2, lens: 'Correctness', score: 8.7, council: { state: 'limit', round: used } }), used);
  await expect(strip(page).getByRole('button', { name: 'Raise max rounds' })).toHaveCount(0);
  await disclosure(page).focus();
  await page.keyboard.press('Enter');
  await expect(disclosure(page)).toBeFocused();
  await expect(panel(page)).toHaveCount(0);
});

test('the tray button is settings only: no score badge, a cue dot when asking or settled', async ({ page }) => {
  await open(page, '/?council');
  await expect(button(page).locator('b')).toHaveCount(0);
  await expect(button(page)).toHaveAccessibleName('Council: Round 2 of 10 · reviewing');
  const dot = () => button(page).locator('.council-glyph').evaluate(node => getComputedStyle(node, '::after').content !== 'none');
  await expect.poll(dot).toBe(false);
  await open(page, '/?council=asking');
  await expect(button(page)).toHaveAccessibleName('Council needs you');
  await expect.poll(dot).toBe(true);
  await open(page, '/?council=passed');
  await expect.poll(dot).toBe(true);
  await open(page, '/?council=accepted');
  await expect(button(page)).toHaveAccessibleName(/^Council: Accepted/);
  await expect.poll(dot).toBe(false);
});

test('in the thread, reviewers are ordinary worker rows with their verdict as status', async ({ page }) => {
  await open(page, '/?council=fixing');
  await page.locator('.team-progress-toggle').first().click();
  const row = page.locator('.team-progress-worker').filter({ hasText: 'Correctness' });
  await expect(row.locator('.team-progress-status')).toHaveText('Scored 8.3 · below 9.5');
  await expect(row).toHaveAttribute('data-status', 'score-below');
});

test('the Agents flyout shows the state line and reviewer rows, no actions', async ({ page }) => {
  await open(page, '/?council=asking');
  await page.locator('#agents-toggle').click();
  const summary = page.locator('.architect-panel .council-summary');
  await expect(summary.locator('.council-summary-state')).toContainText('Needs you');
  await expect(summary.locator('.council-row')).toHaveCount(3);
  await expect(summary.getByRole('button', { name: /Keep fixing|Accept|Lower target/ })).toHaveCount(0);
  await summary.locator('.council-row').first().click();
  await expect(page.locator('.architect-worker-meta strong')).toHaveText('Correctness');
});

/** Every Web Animation on a Council element (the strip, the tray button), by class. */
async function recordMotion(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const animate = Element.prototype.animate;
    (window as any).__motion = [];
    Element.prototype.animate = function (this: Element, ...args: Parameters<Element['animate']>) {
      if (this.closest('.council-strip, .composer-council-button')) (window as any).__motion.push({ name: this.getAttribute('class') ?? this.tagName, frames: JSON.stringify(args[0]) });
      return animate.apply(this, args);
    };
  });
}
const motion = (page: Page): Promise<{ name: string; frames: string }[]> => page.evaluate(() => (window as any).__motion.splice(0));

test('motion: nothing on load or thread switch; the strip enters with a short fade and rise; the state cross-fades; a score lands; the glyph pops for asking', async ({ page }) => {
  await recordMotion(page);
  await open(page, '/?council=fixing');
  await settle(page);
  expect(await motion(page)).toEqual([]);
  await page.locator('.sidebar').getByText('Refine the navigation').click();
  await page.locator('.sidebar').getByText('Make search feel instant').click();
  await expect(strip(page)).toBeVisible(); await page.waitForTimeout(700);
  expect(await motion(page)).toEqual([]);
  await disclosure(page).click();
  await page.evaluate(() => (window as any).__councilSeat({ round: 2, lens: 'Correctness', score: null }));
  await expect(strip(page).locator('.council-strip-state')).toHaveText('Round 2 of 10 · reviewing');
  let played = await motion(page);
  expect(played.map(entry => entry.name)).toContain('council-strip-state');
  expect(JSON.parse(played.find(entry => entry.name === 'council-strip-state')!.frames)[0].opacity).toBe(0.4);
  await page.evaluate(() => (window as any).__councilSeat({ round: 2, lens: 'Correctness', score: 9.0, council: { state: 'fixing', round: 2, lowest: 9.0 } }));
  await expect(strip(page).locator('.council-row-score').first()).toHaveText('9.0');
  played = await motion(page);
  expect(played.some(entry => entry.name === 'council-row-score' && entry.frames.includes('scale'))).toBe(true);
  await page.evaluate(() => (window as any).__councilAsk());
  await expect(strip(page).locator('.council-strip-state')).toHaveText('Needs you');
  await expect.poll(async () => (await page.evaluate(() => (window as any).__motion as { name: string; frames: string }[])).some(entry => entry.name === 'council-glyph' && entry.frames.includes('scale'))).toBe(true);
});

test('motion: the strip enters when the first round starts, and never animates the composer\'s height', async ({ page }) => {
  await recordMotion(page);
  // A settled, dismissed strip comes back when the next round starts: it enters then.
  await open(page, '/?council=fixing');
  await settle(page);
  await page.evaluate(() => (window as any).__councilAsk());
  await strip(page).getByRole('button', { name: 'Accept and finish' }).click();
  await strip(page).getByRole('button', { name: 'Dismiss Council result' }).click();
  await expect(strip(page)).toHaveCount(0);
  await motion(page);
  await page.evaluate(() => (window as any).__councilSeat({ round: 2, lens: 'Correctness', score: null, council: { state: 'reviewing', round: 2, lowest: null } }));
  await expect(strip(page)).toBeVisible();
  await expect.poll(async () => (await page.evaluate(() => (window as any).__motion as { name: string; frames: string }[])).filter(entry => entry.name === 'council-strip')).toHaveLength(1);
  const [enter] = (await motion(page)).filter(entry => entry.name === 'council-strip');
  const frames = JSON.parse(enter.frames);
  expect(frames[0].opacity).toBe(0); expect(frames[0].transform).toBe('translateY(4px)');
  expect(enter.frames).not.toMatch(/height/);
});

test('reduced motion: nothing animates, and every state still lands', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await recordMotion(page);
  await open(page, '/?council=fixing');
  await settle(page);
  await disclosure(page).click();
  await page.evaluate(() => (window as any).__councilSeat({ round: 2, lens: 'Correctness', score: 9.0, council: { state: 'fixing', round: 2, lowest: 9.0 } }));
  await page.evaluate(() => (window as any).__councilAsk());
  await expect(strip(page).locator('.council-strip-state')).toHaveText('Needs you');
  expect(await motion(page)).toEqual([]);
});

test('keyboard: the strip comes before the input, and its controls in reading order', async ({ page, browserName }) => {
  await open(page, '/?council=asking');
  await expect(strip(page).getByRole('button', { name: 'Keep fixing' })).toBeVisible();
  // In document order: the disclosure, the three actions, then the input.
  expect(await page.evaluate(() => [...document.querySelectorAll('#composer .council-strip button, #prompt')].map(node => node.id === 'prompt' ? 'prompt' : node.classList.contains('council-strip-toggle') ? 'toggle' : node.textContent!.trim()))).toEqual(['toggle', 'Keep fixing', 'Lower target', 'Accept and finish', 'prompt']);
  // WebKit's Tab skips buttons unless Full Keyboard Access is on; the order above is what it follows when it is.
  if (browserName === 'webkit') return;
  await disclosure(page).focus();
  const order: string[] = [];
  for (let step = 0; step < 4; step++) { order.push(await page.evaluate(() => (document.activeElement as HTMLElement).textContent?.trim() || document.activeElement!.getAttribute('aria-label') || '')); await page.keyboard.press('Tab'); }
  expect(order.slice(1)).toEqual(['Keep fixing', 'Lower target', 'Accept and finish']);
  await expect(page.getByRole('textbox', { name: 'Message your coding agent' })).toBeFocused();
});

test('asking is read aloud once, through the composer live region', async ({ page }) => {
  await open(page, '/?council=fixing');
  await settle(page);
  await page.evaluate(() => (window as any).__councilAsk());
  await expect(page.locator('#composer-live')).toHaveText(/^Council: Needs you\. /);
});

for (const width of [1280, 560]) {
  test(`the strip fits the composer at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 860 });
    await open(page, '/?council=asking');
    await expect(strip(page)).toBeVisible();
    const fits = await page.evaluate(() => {
      const box = document.querySelector('#composer')!.getBoundingClientRect();
      return [...document.querySelectorAll('#composer .council-strip *')].every(node => { const rect = node.getBoundingClientRect(); return !rect.width || (rect.left >= box.left - 0.5 && rect.right <= box.right + 0.5); });
    });
    expect(fits).toBe(true);
    if (!process.env.COUNCIL_SHOTS) return;
    for (const theme of ['dark', 'light'] as const) for (const kind of ['', 'asking', 'passed', 'accepted', 'limit', 'finished']) {
      await page.addInitScript(mode => localStorage.setItem('pandacode.theme', mode), theme);
      await open(page, `/?council=${kind}`);
      await page.waitForTimeout(400);
      await page.locator('#composer-area').screenshot({ path: `/tmp/pandacode-council/strip-${theme}-${width}-${kind || 'reviewing'}.png` });
      if (kind === 'passed') { await disclosure(page).click(); await page.waitForTimeout(200); await page.locator('#composer-area').screenshot({ path: `/tmp/pandacode-council/strip-${theme}-${width}-expanded.png` }); }
    }
  });
}
});
