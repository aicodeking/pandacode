import { expect, test, type Page } from '@playwright/test';
import { disclosure, strip } from './helpers';

test.setTimeout(60_000);
test.use({ viewport: { width: 1200, height: 540 }, reducedMotion: 'reduce' });

async function preview(page: Page, width: number, state?: 'asking' | 'limit') {
  await page.addInitScript(theme => {
    localStorage.setItem('pandacode.theme', theme);
    localStorage.setItem('pandacode.uiScale', '1.6');
  }, width === 360 ? 'dark' : 'light');
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, `
      if (command === 'prompt_image') return null;
      if (command === 'architect_get' && args.sessionId === 'session-1') {
        const team = architect.get(args.sessionId);
        if (team?.councilStatus) {
          team.config.designMode = { variations: 3, rounds: 2, implement: true };
          team.designStatus = {
            stage: 'complete', hasDesignDoc: true, designDocValid: true, designDocRefined: true,
            hasTokens: true, artboardCount: 6, hasCycleArtboards: true, round: 2, roundsCompleted: 2,
            roundsTarget: 2, variationsCompleted: 3, variationsTarget: 3, distinctModels: 4,
            modelsReady: true, implemented: true, implementRequired: true, notice: null
          };
        }
        return team;
      }
      switch (command) {
    `) });
  });
  await page.goto(state ? '/?council=' + state : '/');
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 30_000 });
  // Team data and restored captures can arrive after the transcript's first paint.
  await expect(state ? strip(page) : page.locator('#attachments [data-missing="true"]')).toBeVisible({ timeout: 30_000 });
  const form = page.locator('#composer');
  await page.addStyleTag({ content: `#composer { width: ${width}px }` });
  await expect(form).toHaveCSS('width', width + 'px');
  await expect.poll(() => page.locator('#prompt').evaluate(node => parseFloat(getComputedStyle(node).fontSize))).toBeCloseTo(25.6, 1);
  return form;
}

for (const width of [360, 420]) {
  for (const state of ['asking', 'limit'] as const) {
    test(`Council ${state} and completed Design disclose independently at ${width}px and 160%`, async ({ page }) => {
      const form = await preview(page, width, state);
      const design = form.locator('.design-mode-strip[data-stage="complete"]');
      const toggle = design.locator('.design-mode-strip-toggle');
      const details = design.locator('.design-mode-details');
      const reviewers = strip(page).locator('.council-row');
      await expect(strip(page).locator('.council-strip-score')).toHaveText(state === 'asking' ? '8.3 / 9.5' : '8.7 / 9.5');
      await expect(disclosure(page)).toHaveAttribute('aria-expanded', 'false');
      await expect(toggle).toHaveAttribute('aria-expanded', 'false');
      await toggle.press('Enter');
      await expect(details).toBeVisible();
      await expect(reviewers).toHaveCount(0);
      await disclosure(page).press('Enter');
      await expect(reviewers).toHaveCount(3);
      await expect(details).toBeVisible();
      await expect(form.locator('[data-action="design-mode-advance"], [data-action="design-mode-accept"]')).toHaveCount(0);
      for (const name of ['Keep fixing', 'Lower target', 'Accept and finish', 'Raise max rounds']) {
        const action = form.getByRole('button', { name, exact: true });
        const eligible = (state === 'limit') === (name === 'Raise max rounds');
        await expect(action).toHaveCount(eligible ? 1 : 0);
        if (eligible) {
          await expect(action).toBeEnabled();
          await action.focus();
          await expect(action).toBeInViewport({ ratio: 0.99 });
          await expect(page.locator('#prompt')).toBeInViewport();
        }
      }
      await toggle.press('Enter');
      await expect(details).toBeHidden();
      await expect(reviewers).toHaveCount(3);
    });
  }
}

for (const width of [298, 360, 420]) {
  test(`restored document and missing image attachments stay removable in order at ${width}px and 160%`, async ({ page, browserName }) => {
    const name = 'navigation-and-keyboard-accessibility-review-before-the-next-release.md';
    const text = 'Keep my draft';
    await page.addInitScript(({ name, text }) => {
      localStorage.setItem('pandacode.draft:session-1', JSON.stringify({ t: Date.now(), text, a: [
        { kind: 'document', id: 'notes', name, path: '/docs/' + name, size: 5, text: 'Notes', method: 'text', truncated: false },
        { kind: 'image', id: '11111111-1111-4111-8111-111111111111', name: 'screen.png', width: 640, height: 400, thumbnail: 'data:image/jpeg;base64,/9j/4AAQSkZJRg==', source: 'paste' },
      ] }));
    }, { name, text });
    const form = await preview(page, width);
    const chips = form.locator('#attachments .prompt-chip');
    const prompt = form.locator('#prompt');
    await expect(prompt).toHaveValue(text);
    await expect(chips.locator('.prompt-chip-name')).toHaveText([name, 'screen.png']);
    const label = chips.first().locator('.prompt-chip-name');
    expect(await label.evaluate(node => node.scrollWidth <= node.clientWidth + 1)).toBe(true);
    await expect(chips.first()).not.toHaveAttribute('data-missing', 'true');
    await expect(chips.last().getByText('File missing')).toBeVisible();
    const documentButton = form.getByRole('button', { name: 'Remove ' + name, exact: true });
    const imageButton = form.getByRole('button', { name: 'Remove screen.png', exact: true });
    await prompt.focus();
    for (const button of [imageButton, documentButton]) {
      await page.keyboard.press(browserName === 'webkit' && process.platform === 'darwin' ? 'Alt+Shift+Tab' : 'Shift+Tab');
      await expect(button).toBeFocused();
      await expect(button).toBeInViewport({ ratio: 0.99 });
      if (button === imageButton) await expect(chips.last().getByText('File missing')).toBeInViewport({ ratio: 0.99 });
      const box = await button.boundingBox();
      expect(Math.min(box!.width, box!.height)).toBeGreaterThanOrEqual(28);
    }
    await page.keyboard.press('Enter');
    await expect(chips).toHaveCount(1);
    await expect(chips.first()).toContainText('File missing');
    await imageButton.press('Enter');
    await expect(chips).toHaveCount(0);
    await expect(prompt).toHaveValue(text);
  });
}
