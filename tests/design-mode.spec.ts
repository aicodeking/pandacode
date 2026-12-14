import { expect, test, type Page } from '@playwright/test';
import { replaceEditor } from './file-editor-helper';

const button = (page: Page) => page.locator('.composer-design-mode-button');
const panel = (page: Page) => page.locator('.design-mode-panel');
const toggle = (page: Page) => panel(page).getByRole('switch', { name: 'Design mode' });
const option = (page: Page, field: string, name: string) =>
  panel(page).locator(`[data-field="${field}"]`).getByRole('button', { name, exact: true });
const strip = (page: Page) => page.locator('#composer .design-mode-strip');
const drawerToggle = (page: Page) => strip(page).locator('.design-mode-strip-toggle');
const drawer = (page: Page) => strip(page).locator('.design-mode-details');

test.setTimeout(60_000);

/** Intercepts preview IPC calls for assertions and optional native refusal simulation. */
async function open(
  page: Page,
  url = '/',
  refuse: Record<string, string> = {},
): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const body = (await response.text()).replace(
      /switch\s*\(command\)\s*\{/,
      `
      if (command === 'architect_set_design_mode') (window.__designModeCalls ??= []).push(structuredClone(args.designMode));
      if (command === 'architect_design_mode_advance') (window.__designModeAdvances ??= []).push(args.sessionId);
      if (command === 'architect_design_mode_advance' && window.__holdDesignAdvance) {
        await new Promise(resolve => { window.__releaseDesignAdvance = resolve; });
      }
      if (command === 'design_doc_read' && window.__holdDesignDocRead) {
        await new Promise(resolve => { window.__releaseDesignDocRead = resolve; });
      }
      if (command === 'architect_design_mode_accept') (window.__designModeAccepts ??= []).push(args.sessionId);
      if (command === 'architect_get' && window.__pauseDesignFoundation) {
        const team = architect.get(args.sessionId);
        if (team?.designStatus) {
          team.status = 'paused';
          team.designStatus.notice = team.designStatus.designDocValid && team.designStatus.hasTokens
            ? null : 'Design Mode is waiting for a valid DESIGN.md and design tokens.';
        }
        return team;
      }
      if (command === 'design_canvas_read' && window.__corruptDesignLayout) previewDesignFor(args).corruptCanvas();
      if (command === 'design_system_save') (window.__designSystemSaves ??= []).push(structuredClone(args));
      if (command === 'design_doc_save') (window.__designDocSaves ??= []).push(structuredClone(args));
      if (command === 'design_system_read' && window.__removeDesignTokens) {
        window.__removeDesignTokens = false;
        previewDesignFor(args).corruptSystem('', false);
      }
      if (['workspace_file_stamp', 'read_file', 'write_workspace_file'].includes(command) && args.path === 'DESIGN.md') {
        (window.__genericDesignDocCalls ??= []).push(command);
      }
      if (command === 'design_system_save' && args.designDoc && window.__partialDesignSave) {
        const latest = window.__partialDesignSave;
        window.__partialDesignSave = false;
        previewDesignFor(args, true).systemSave(args.tokens, args.rules, args.expectedModified);
        previewDesignFor(args).setDesignDoc(latest);
        studioDesignChanged(args, 'system');
        throw new Error('DESIGN.md conflict: it changed during publication. Reload before saving.');
      }
      if (${JSON.stringify(refuse)}[command]) throw new Error(${JSON.stringify(refuse)}[command]);
      switch (command) {
    `,
    );
    await route.fulfill({ response, body });
  });
  await page.goto(url);
  await expect(page.getByRole('textbox', { name: 'Message your coding agent' })).toBeVisible({ timeout: 30_000 });
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 30_000 });
  if (url.includes('designMode')) {
    await expect(strip(page)).toBeVisible({ timeout: 30_000 });
  }
}

const calls = (page: Page) => page.evaluate(() => (window as any).__designModeCalls ?? []);
const systemSaves = (page: Page) => page.evaluate(() => (window as any).__designSystemSaves ?? []);

/** Opens the Design Studio System tab in the mounted app, opening the right rail if collapsed in docked mode. */
async function openStudioSystemTab(page: Page): Promise<void> {
  const studio = page.locator('#design-panel');
  await expect(studio).toBeVisible({ timeout: 15_000 });
  const systemTab = studio.getByRole('tab', { name: 'System', exact: true });
  if (!(await systemTab.isVisible())) {
    const panelsBtn = studio.locator('[data-design="inspector"]');
    if (await panelsBtn.isVisible()) await panelsBtn.click();
  }
  await expect(systemTab).toBeVisible({ timeout: 10_000 });
  await systemTab.click();
  await expect(studio.locator('.design-system-editor')).toBeVisible({ timeout: 10_000 });
}

test.describe('Design mode', () => {
  test('first send honors an explicit Design Mode opt-out on an empty task', async ({ page }) => {
    await open(page);
    await button(page).click();
    await panel(page).getByLabel('Turn on for new threads').check();
    await page.keyboard.press('Escape');
    await page.locator('.new-task-button').click();
    await expect(page.locator('.new-task-welcome')).toBeVisible();
    await button(page).click();
    await toggle(page).click();
    await expect(button(page)).toHaveAttribute('data-on', '');
    await toggle(page).click();
    await expect.poll(() => calls(page)).toEqual([expect.objectContaining({ variations: 3 }), null]);
    await expect(button(page)).not.toHaveAttribute('aria-busy', 'true');
    await page.keyboard.press('Escape');
    const prompt = page.locator('#prompt');
    await prompt.fill('Add a search box');
    await prompt.press('Enter');
    await expect(page.locator('#transcript')).toContainText('Add a search box');
    await expect(strip(page)).toHaveCount(0);
    expect(await calls(page)).toHaveLength(2);
  });

  test('a pending strip action keeps focus and draft in the composer', async ({ page }) => {
    await open(page, '/?designMode=exploring');
    await page.evaluate(() => { (window as any).__holdDesignAdvance = true; });
    await drawerToggle(page).click();
    await drawer(page).getByRole('button', { name: 'Skip to implement' }).press('Enter');
    await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseDesignAdvance)).toBe('function');
    const prompt = page.locator('#prompt');
    await prompt.fill('Follow-up draft');
    await page.evaluate(() => (window as any).__releaseDesignAdvance());
    await expect(strip(page)).toHaveAttribute('data-stage', 'implementing');
    await page.evaluate(() => new Promise(resolve =>
      requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(resolve))),
    ));
    await expect(prompt).toBeFocused();
    await expect(prompt).toHaveValue('Follow-up draft');
  });

  test('forced colors distinguish a selected segment from its keyboard focus', async ({ page }) => {
    await page.emulateMedia({ forcedColors: 'active' });
    await open(page);
    test.skip(!(await page.evaluate(() => matchMedia('(forced-colors: active)').matches)), 'Browser lacks forced colors.');
    await button(page).click();
    const selected = panel(page).locator('[data-field="variations"] [aria-pressed="true"]');
    if (await page.evaluate(() => CSS.supports('forced-color-adjust', 'none'))) {
      await expect(selected).toHaveCSS('forced-color-adjust', 'none');
      const colors = await selected.evaluate(el => {
        const s = getComputedStyle(el);
        const probe = document.createElement('span');
        probe.style.forcedColorAdjust = 'none';
        probe.style.backgroundColor = 'Highlight';
        document.body.append(probe);
        const highlight = getComputedStyle(probe).backgroundColor;
        probe.remove();
        return { bg: s.backgroundColor, fg: s.color, highlight };
      });
      expect(colors.bg).not.toBe('rgba(0, 0, 0, 0)');
      expect(colors.bg).not.toBe('transparent');
      expect(colors.bg).toBe(colors.highlight);
      expect(colors.bg).not.toBe(colors.fg);
    }
    await expect(selected).toHaveCSS('outline-style', 'none');
    await page.keyboard.press('Tab');
    await expect(selected).toBeFocused();
    await expect(selected).toHaveCSS('outline-width', '2px');
    await expect(selected).toHaveCSS('outline-offset', '2px');
  });

  for (const theme of ['light', 'dark'] as const) {
    test(`off popover labels clear AA contrast in ${theme} theme and Settings closes the menu`, async ({ page }) => {
      await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
      await page.addInitScript(value => localStorage.setItem('pandacode.theme', value), theme);
      await open(page);
      await button(page).click();
      await expect(panel(page).locator('.design-mode-options')).toHaveCSS('opacity', '1');
      const ratios = await panel(page).evaluate(async (menu, scheme) => {
        const { contrastRatio } = await import('/src/design-tokens.ts' as string);
        const canvas = document.createElement('canvas');
        canvas.width = canvas.height = 1;
        const ctx = canvas.getContext('2d')!;
        // Compare even against the lightest/darkest possible backdrop, before blur.
        ctx.fillStyle = scheme === 'dark' ? 'white' : 'black';
        ctx.fillRect(0, 0, 1, 1);
        ctx.fillStyle = getComputedStyle(menu).backgroundColor;
        ctx.fillRect(0, 0, 1, 1);
        const [r, g, b] = ctx.getImageData(0, 0, 1, 1).data;
        const bg = `rgb(${r}, ${g}, ${b})`;
        return [...menu.querySelectorAll('#design-mode-about, .design-mode-field > span, .design-mode-defaults-hint, .design-mode-new, .ds-seg > button')]
          .map(node => [node.textContent, contrastRatio(getComputedStyle(node).color, bg)] as const);
      }, theme);
      expect(ratios.length).toBeGreaterThan(0);
      for (const [label, ratio] of ratios) expect(ratio, label ?? '').toBeGreaterThanOrEqual(4.5);
      await page.keyboard.press('Meta+,');
      await expect(page.getByRole('region', { name: 'Settings', exact: true })).toBeVisible();
      await expect(panel(page)).toHaveCount(0);
    });
  }

  for (const viewport of [{ width: 1280, height: 840 }, { width: 680, height: 760 }]) {
    test(`worker drawer fits above the composer at ${viewport.width}×${viewport.height}`, async ({ page }) => {
      await page.setViewportSize(viewport);
      await page.emulateMedia({ reducedMotion: 'reduce' });
      await open(page, '/?designMode=refining');
      await drawerToggle(page).click();
      const groups = drawer(page).locator('.design-mode-groups');
      await expect(groups).toBeVisible();
      await expect(groups).toHaveCSS('overflow-y', 'auto');
      expect(await groups.evaluate(el => el.scrollHeight)).toBeGreaterThan(190);
      expect((await groups.boundingBox())!.height).toBeLessThanOrEqual(190);
      const actions = drawer(page).getByRole('group', { name: 'Design mode actions' });
      expect((await actions.boundingBox())!.y).toBeGreaterThanOrEqual((await groups.boundingBox())!.y + (await groups.boundingBox())!.height);
      const dockClear = () => expect.poll(async () => {
        const [dock, progress] = await Promise.all([page.locator('#action-dock').boundingBox(), strip(page).boundingBox()]);
        if (!dock || !progress) return false;
        return dock.y + dock.height <= progress.y || progress.y + progress.height <= dock.y
          || dock.x + dock.width <= progress.x || progress.x + progress.width <= dock.x;
      }).toBe(true);
      await dockClear();
      const studio = strip(page).getByRole('button', { name: 'Open Studio' });
      await expect(studio).toBeInViewport({ ratio: 1 });
      await studio.click({ trial: true });
      if (viewport.width === 680) {
        const inspector = page.locator('#inspector');
        await page.locator('#inspector-toggle').click();
        await expect(inspector).toBeVisible();
        await dockClear();
        await inspector.getByRole('button', { name: 'Hide inspector' }).click();
        await studio.click({ trial: true });
      }
    });
  }

  test('an action that finishes in another thread keeps focus in Chat and omits Design mode there', async ({ page }) => {
    await open(page, '/?designMode=exploring');
    await page.evaluate(() => { (window as any).__holdDesignAdvance = true; });
    await drawerToggle(page).click();
    await drawer(page).getByRole('button', { name: 'Skip to implement' }).click();
    await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseDesignAdvance)).toBe('function');
    await page.getByRole('button', { name: 'New chat', exact: true }).click();
    await expect(page.locator('#breadcrumb')).toHaveText('Chat');
    await expect(button(page)).toHaveCount(0);
    await expect(strip(page)).toHaveCount(0);
    const sidebarToggle = page.locator('#sidebar-toggle');
    await sidebarToggle.focus();
    await page.evaluate(() => (window as any).__releaseDesignAdvance());
    await expect.poll(() => page.evaluate(async () => {
      const { invoke } = await import('/src/preview.ts' as string);
      const team = await invoke('architect_get', { sessionId: 'session-1' });
      return team.designStatus.stage;
    })).toBe('implementing');
    await page.evaluate(() => new Promise(resolve =>
      requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(resolve)))));
    await expect(sidebarToggle).toBeFocused();
  });

  test('composer button opens popover, toggles Design Mode ON (auto-starting team), updates & persists defaults, and Escape returns focus', async ({ page }) => {
    await open(page);
    await expect(button(page)).toBeVisible();
    await expect(button(page)).toHaveAccessibleName('Design mode: off');
    await expect(page.locator('#team-trigger')).toHaveAccessibleName('Team: off');

    // Open glass popover
    await button(page).click();
    await expect(panel(page)).toBeVisible();
    await expect(toggle(page)).toBeFocused();
    await expect(button(page)).toHaveAttribute('aria-expanded', 'true');

    // Verify offered segmented options and inactive defaults cue while OFF
    await expect(panel(page).locator('.design-mode-options')).toHaveAttribute('data-inactive', 'true');
    await expect(panel(page).locator('.design-mode-defaults-hint')).toBeVisible();
    await expect(panel(page).locator('[data-field="variations"] > button')).toHaveText(['2', '3', '4', '5']);
    await expect(panel(page).locator('[data-field="rounds"] > button')).toHaveText(['1', '2', '3', '4']);
    await expect(panel(page).locator('[data-field="implement"] > button')).toHaveText(['Implement', 'Design only']);

    // While OFF, changing options updates saved defaults without starting a team
    await option(page, 'variations', '4').click();
    await option(page, 'rounds', '3').click();
    await option(page, 'implement', 'Design only').click();
    await expect(option(page, 'variations', '4')).toHaveAttribute('aria-pressed', 'true');
    await expect(option(page, 'rounds', '3')).toHaveAttribute('aria-pressed', 'true');
    await expect(option(page, 'implement', 'Design only')).toHaveAttribute('aria-pressed', 'true');
    await expect(page.locator('#team-trigger')).toHaveAccessibleName('Team: off');
    expect(await calls(page)).toEqual([]);

    // Toggling Design Mode ON auto-starts an automatic team and applies saved defaults
    await toggle(page).click();
    await expect(panel(page).locator('.design-mode-options')).toHaveAttribute('data-inactive', 'false');
    await expect(panel(page).locator('.design-mode-defaults-hint')).toBeHidden();
    await expect(page.locator('#team-trigger')).toHaveAccessibleName(/: on$/);
    await expect.poll(() => calls(page)).toEqual([{ variations: 4, rounds: 3, implement: false }]);
    await expect(button(page)).toHaveAttribute('data-on', '');
    await expect(strip(page)).toBeVisible();

    // Live updates while ON send updated configs and persist to localStorage
    await option(page, 'variations', '5').click();
    await option(page, 'rounds', '2').click();
    await option(page, 'implement', 'Implement').click();
    await expect.poll(() => calls(page)).toEqual([
      { variations: 4, rounds: 3, implement: false },
      { variations: 5, rounds: 3, implement: false },
      { variations: 5, rounds: 2, implement: false },
      { variations: 5, rounds: 2, implement: true },
    ]);

    const saved = await page.evaluate(() => JSON.parse(localStorage.getItem('pandacode.designMode') ?? 'null'));
    expect(saved).toMatchObject({ variations: 5, rounds: 2, implement: true });

    // Escape closes popover and returns focus to composer Design Mode button
    await page.keyboard.press('Escape');
    await expect(panel(page)).toHaveCount(0);
    await expect(button(page)).toBeFocused();
    await expect(button(page)).toHaveAttribute('aria-expanded', 'false');

    // Expanding the strip drawer on a fresh waiting thread renders neither Skip to implement nor Accept & finish
    await expect(strip(page)).toHaveAttribute('data-stage', 'waiting');
    await drawerToggle(page).click();
    await expect(drawer(page)).toBeVisible();
    await expect(strip(page).locator('[data-action="design-mode-advance"]')).toHaveCount(0);
    await expect(strip(page).locator('[data-action="design-mode-accept"]')).toHaveCount(0);

    // Reload verifies defaults persisted in localStorage
    await page.reload();
    await expect(button(page)).toBeVisible({ timeout: 30_000 });
    await button(page).click();
    await expect(option(page, 'variations', '5')).toHaveAttribute('aria-pressed', 'true');
    await expect(option(page, 'rounds', '2')).toHaveAttribute('aria-pressed', 'true');
    await expect(option(page, 'implement', 'Implement')).toHaveAttribute('aria-pressed', 'true');
  });

  test('native refusal shows alert in popover and keeps true state', async ({ page }) => {
    await open(page, '/?designMode=exploring', { architect_set_design_mode: 'Design mode locked by host.' });
    await button(page).click();
    await expect(toggle(page)).toBeChecked();
    await option(page, 'variations', '5').click();
    await expect(panel(page).getByRole('alert')).toHaveText('Design mode was not changed: Design mode locked by host.');
    await expect(option(page, 'variations', '3')).toHaveAttribute('aria-pressed', 'true');
  });

  test('progress strip renders every stage, expands grouped multi-model worker drawer, and transitions on Skip to implement and Accept & finish', async ({ page }) => {
    await open(page, '/?designMode=philosophy');

    // 1. philosophy stage
    await expect(strip(page)).toHaveAttribute('data-stage', 'philosophy');
    await expect(strip(page).locator('.design-mode-strip-state')).toHaveText('Authoring DESIGN.md & tokens');
    await expect(strip(page).locator('.design-mode-steps')).toBeHidden();
    await drawerToggle(page).click();
    await expect(strip(page).locator('[data-step="philosophy"]')).toHaveAttribute('data-step-state', 'active');
    await drawerToggle(page).click();
    await expect(strip(page).locator('[data-action="design-mode-open-doc"]')).toHaveCount(0);

    // 2. exploring stage with multi-model workers & distinct model badge
    await page.evaluate(() => (window as any).__designModeSeed('exploring'));
    await expect(strip(page)).toHaveAttribute('data-stage', 'exploring');
    await expect(strip(page).locator('.design-mode-strip-state')).toHaveText('Round 1 of 2 · exploring 2/3 variations');
    await expect(strip(page).locator('.design-mode-chip')).toHaveText(['3 models', '2 boards']);
    await expect(strip(page).locator('.design-mode-steps')).toBeHidden();
    await expect(strip(page).locator('[data-action="design-mode-open-doc"]')).toBeVisible();
    await drawerToggle(page).click();
    await expect(drawer(page).locator('.design-mode-steps')).toBeVisible();
    await expect(strip(page).locator('[data-step="philosophy"]')).toHaveAttribute('data-step-state', 'done');
    await expect(strip(page).locator('[data-step="exploring"]')).toHaveAttribute('data-step-state', 'active');
    await expect(strip(page).locator('[aria-current="step"]')).toHaveAttribute('data-step', 'exploring');
    await expect(strip(page).locator('.design-mode-step .sr-only')).toHaveText([', done', ', in progress', ', pending', ', pending']);
    // Workers grouped by round & phase with distinct model chips
    await expect(drawerToggle(page)).toHaveAttribute('aria-expanded', 'true');
    await expect(drawer(page)).toBeVisible();
    await expect(drawer(page).locator('.design-mode-group-title')).toHaveText([
      'DESIGN.md',
      'Tokens',
      'Round 1 · Variation',
    ]);
    await expect(drawer(page).locator('.design-mode-worker-model')).toHaveText([
      'sonnet',
      'gpt-5-codex',
      'sonnet',
      'gpt-5-codex',
      'deepseek-v4-pro',
    ]);

    // 3. refining stage
    await page.evaluate(() => (window as any).__designModeSeed('refining'));
    await expect(strip(page)).toHaveAttribute('data-stage', 'refining');
    await expect(strip(page).locator('.design-mode-strip-state')).toHaveText('Round 1 of 2 · refining philosophy');
    await expect(strip(page).locator('.design-mode-chip')).toHaveText(['4 models', '3 boards']);
    await expect(strip(page).locator('[data-step="refining"]')).toHaveAttribute('data-step-state', 'active');
    await expect(drawer(page).locator('.design-mode-group-title')).toContainText(['Round 1 · Critique']);
    await expect(drawer(page).locator('.design-mode-worker-model')).toContainText(['glm-5.3']);

    // 4. Skip to implement action transitions cleanly to implementing and marks bypassed Refine step skipped
    const advanceBtn = drawer(page).locator('[data-action="design-mode-advance"]');
    await expect(advanceBtn).toBeVisible();
    await advanceBtn.click();
    await expect(strip(page)).toHaveAttribute('data-stage', 'implementing');
    await expect(strip(page).locator('.design-mode-strip-state')).toHaveText('Implementing finalized design');
    await expect(strip(page).locator('[data-step="refining"]')).toHaveAttribute('data-step-state', 'skipped');
    await expect(strip(page).locator('[data-step="refining"] .sr-only')).toHaveText(', skipped');
    await expect(strip(page).locator('[data-step="implementing"]')).toHaveAttribute('data-step-state', 'active');
    await expect(drawer(page).locator('[data-action="design-mode-advance"]')).toHaveCount(0);

    // 5. Accept & finish action transitions cleanly to accepted
    const acceptBtn = drawer(page).locator('[data-action="design-mode-accept"]');
    await expect(acceptBtn).toBeVisible();
    await acceptBtn.click();
    await expect(strip(page)).toHaveAttribute('data-stage', 'accepted');
    await expect(strip(page).locator('.design-mode-strip-state')).toHaveText('Design accepted');
    await expect(strip(page).locator('[data-action="design-mode-dismiss"]')).toBeVisible();

    // 6. complete stage also renders cleanly, collapses drawer, and can be dismissed
    await page.evaluate(() => (window as any).__designModeSeed('complete'));
    await expect(strip(page)).toHaveAttribute('data-stage', 'complete');
    await expect(strip(page).locator('.design-mode-strip-state')).toHaveText('Design implemented');
    await expect(strip(page).locator('[data-step="implementing"]')).toHaveAttribute('data-step-state', 'done');
    await drawerToggle(page).click();
    await expect(drawerToggle(page)).toHaveAttribute('aria-expanded', 'false');
    await expect(drawer(page)).toBeHidden();
    await strip(page).locator('[data-action="design-mode-dismiss"]').click();
    await expect(strip(page)).toHaveCount(0);
  });

  test('Open Studio switches to Design tab, moves keyboard focus into Studio, and Open DESIGN.md opens DESIGN.md in file inspector', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await open(page, '/?designMode=exploring');
    await expect(strip(page)).toBeVisible();

    // Open Studio from the Design Mode popover moves keyboard focus into the Design tab/panel (never document.body)
    await button(page).click();
    await expect(panel(page)).toBeVisible();
    await panel(page).locator('[data-panel-action="open-studio"]').click();
    const designTab = page.locator('.inspector-tab[data-view="design"] .inspector-tab-button');
    await expect(designTab).toHaveAttribute('aria-selected', 'true');
    await expect(page.locator('#design-panel')).toBeVisible();
    await expect.poll(() =>
      page.evaluate(() => {
        const active = document.activeElement;
        if (!active || active === document.body) return false;
        return Boolean(active.closest('#design-panel') || active.closest('.inspector-tab[data-view="design"]'));
      }),
    ).toBe(true);

    // Open DESIGN.md opens DESIGN.md in the floating file inspector with rendered Markdown
    await strip(page).locator('[data-action="design-mode-open-doc"]').click();
    const filePanel = page.locator('#file-panel');
    await expect(filePanel).toBeVisible();
    await expect(page.locator('#file-view')).toHaveAttribute('data-path', 'DESIGN.md');
    await expect(page.locator('#file-view')).toContainText('Orbit Design Philosophy');
    await expect(page.locator('#file-view')).toContainText('Aesthetic Direction');
    expect(await page.evaluate(() => (window as any).__genericDesignDocCalls ?? [])).toEqual([]);
  });

  test('the file inspector refuses an unverified DESIGN.md', async ({ page }) => {
    await open(page, '/?designMode=exploring');
    await page.evaluate(() => (window as any).__setDesignDoc('', {
      unverified: true, warning: 'DESIGN.md must be UTF-8 text.',
    }));
    await strip(page).getByRole('button', { name: 'Open DESIGN.md' }).click();
    await expect(page.locator('#file-panel')).toContainText('DESIGN.md must be UTF-8 text.');
    expect(await page.evaluate(() => (window as any).__genericDesignDocCalls ?? [])).toEqual([]);
  });

  test('the worker drawer toggle retains keyboard focus when the team settles', async ({ page }) => {
    await open(page, '/?designMode=exploring');
    const control = drawerToggle(page);
    await control.focus();
    await page.keyboard.press('Space');
    await expect(control).toHaveAttribute('aria-expanded', 'true');
    await page.evaluate(async () => {
      const { invoke } = await import('/src/preview.ts' as string);
      const team = await invoke('architect_get', { sessionId: 'session-1' });
      (window as any).__previewEmit('architect-event', {
        ...team, status: 'completed', revision: team.revision + 1,
        workers: team.workers.map((worker: { status: string }) => ({ ...worker, status: 'completed' })),
        designStatus: { ...team.designStatus, roundsCompleted: 1, artboardCount: 1, hasCycleArtboards: false },
      });
    });
    await expect(page.locator('#composer')).not.toHaveClass(/composer-running/);
    await expect(control).toBeFocused();
    await expect(drawer(page)).toBeVisible();
    await expect(strip(page).locator('[aria-current="step"]')).toHaveAttribute('data-step', 'exploring');
  });

  test('saving DESIGN.md alone in the file inspector leaves Design Mode waiting for tokens', async ({ page }) => {
    await open(page, '/?designMode=philosophy');
    const original = ['# Philosophy', '## Typography', '## Components', 'Readable and consistent. '.repeat(18)].join('\n\n');
    const initial = await page.evaluate(async content => {
      (window as any).__removeDesignTokens = true;
      const { invoke } = await import('/src/preview.ts' as string);
      const snapshot = await invoke('design_system_read', { projectId: 'project-1', sessionId: 'session-1' });
      (window as any).__setDesignDoc(content);
      return snapshot;
    }, original);
    expect(initial.hasSystem).toBe(false);
    await expect(strip(page)).toContainText('Tokens needed');
    await strip(page).getByRole('button', { name: 'Open DESIGN.md' }).click();
    const file = page.locator('#file-view');
    const changed = original.replace('Readable', 'Legible');
    await replaceEditor(page, 'DESIGN.md', changed);
    await file.getByRole('button', { name: 'Save', exact: true }).click();
    await expect(page.locator('#toast')).toContainText('File saved');
    await expect(strip(page)).toHaveAttribute('data-stage', 'philosophy');
    await expect(strip(page)).toContainText('Tokens needed');
    const { designDoc, ...after } = await page.evaluate(async () => {
      const { invoke } = await import('/src/preview.ts' as string);
      const result = await invoke('design_system_read', { projectId: 'project-1', sessionId: 'session-1' });
      return { designDoc: result.designDoc, hasSystem: result.hasSystem, modified: result.modified, rules: result.rules, tokens: result.tokens, tokensCss: result.tokensCss };
    });
    expect(designDoc).toBe(changed);
    expect(initial).toMatchObject(after);
    expect(await systemSaves(page)).toEqual([]);
  });

  test('editing DESIGN.md in the file inspector saves through the pinned checkout', async ({ page }) => {
    await open(page, '/?designMode=exploring');
    await strip(page).getByRole('button', { name: 'Open DESIGN.md' }).click();
    const file = page.locator('#file-view');
    await replaceEditor(page, 'DESIGN.md', '# Philosophy from the file editor');
    await file.getByRole('button', { name: 'Save', exact: true }).click();
    await expect(page.locator('#toast')).toContainText('File saved');
    const [saved] = await page.evaluate(() => (window as any).__designDocSaves ?? []);
    expect(saved).toMatchObject({
      projectId: 'project-1', sessionId: 'session-1', designDoc: '# Philosophy from the file editor',
      expectedCheckout: expect.any(String), expectedDesignDocModified: expect.any(Number),
    });
    expect(await systemSaves(page)).toEqual([]);
    await replaceEditor(page, 'DESIGN.md', '# A second file edit');
    await file.getByRole('button', { name: 'Save', exact: true }).click();
    await expect(file.getByRole('button', { name: 'Save', exact: true })).toBeDisabled();
    const [, second] = await page.evaluate(() => (window as any).__designDocSaves);
    expect(second.expectedCheckout).toBe(saved.expectedCheckout);
    expect(second.expectedDesignDocModified).toBeGreaterThan(saved.expectedDesignDocModified);
    expect(await page.evaluate(() => (window as any).__genericDesignDocCalls ?? [])).toEqual([]);
  });

  for (const change of ['checkout', 'revision'] as const) {
    test(`file inspector rejects a stale DESIGN.md ${change} even when the text matches`, async ({ page }) => {
      await open(page, '/?designMode=exploring');
      await strip(page).getByRole('button', { name: 'Open DESIGN.md' }).click();
      const file = page.locator('#file-view');
      const draft = '# Keep this draft after the conflict';
      const input = await replaceEditor(page, 'DESIGN.md', draft);
      const before = await page.evaluate(async change => {
        const route = { projectId: 'project-1', sessionId: 'session-1' };
        const { invoke } = await import('/src/preview.ts' as string);
        const snapshot = await invoke('design_system_read', route);
        if (change === 'checkout') (window as any).__previewSwapDesignBranch(route, { newCheckout: true });
        else (window as any).__setDesignDoc(snapshot.designDoc);
        return snapshot.designDoc;
      }, change);
      await file.getByRole('button', { name: 'Save', exact: true }).click();
      await expect(page.locator('#toast')).toContainText(change === 'checkout' ? /checkout changed/i : /DESIGN\.md conflict/i);
      await expect(input).toContainText(draft);
      await expect(file.getByRole('button', { name: 'Save', exact: true })).toBeEnabled();
      expect(await page.evaluate(async () => {
        const { invoke } = await import('/src/preview.ts' as string);
        return (await invoke('design_system_read', { projectId: 'project-1', sessionId: 'session-1' })).designDoc;
      })).toBe(before);
    });
  }

  test('saving foundations in Studio refreshes the paused Design Mode strip', async ({ page }) => {
    await page.addInitScript(() => { (window as any).__pauseDesignFoundation = true; });
    await open(page, '/?designMode=philosophy');
    const notice = strip(page).locator('.design-mode-strip-notice');
    await expect(notice).toContainText('waiting for a valid DESIGN.md and design tokens');
    await strip(page).getByRole('button', { name: 'Open Studio' }).click();
    await openStudioSystemTab(page);
    const editor = page.locator('#design-panel .design-system-editor');
    await editor.locator('details[data-section="design-doc"] > summary').click();
    await editor.getByRole('textbox', { name: 'DESIGN.md philosophy' }).fill([
      '# Design philosophy',
      'Use a clear hierarchy of information and actions. Give primary actions a consistent position and keep adjacent explanations short.',
      '## Visual foundations',
      'Use semantic color, spacing and typography tokens. Give body text a comfortable line length and keep it readable in light and dark themes.',
      '## Components and layout',
      'Keep focus visible when navigating with the keyboard. Group related actions and let cards reflow on smaller screens so labels stay easy to read.',
    ].join('\n\n'));
    await editor.getByRole('button', { name: 'Save system' }).click();
    await expect(editor.locator('.design-system-status')).toHaveText('DESIGN.md saved.');
    await expect(strip(page)).toHaveAttribute('data-stage', 'exploring');
    await expect(notice).toHaveCount(0);
  });

  test('Design Studio System panel displays DESIGN.md status, edits & saves DESIGN.md, opens it, and preserves it on token-only saves', async ({ page }) => {
    await open(page, '/?designMode=philosophy');

    // Open Design Studio via progress strip and navigate to System tab
    await strip(page).locator('[data-action="design-mode-open-studio"]').click();
    await openStudioSystemTab(page);

    const studio = page.locator('#design-panel');
    const docSection = studio.locator('[data-section="design-doc"]');
    const badge = docSection.locator('.design-doc-badge');
    const docInput = studio.locator('textarea[data-design-doc]');

    // Initially no DESIGN.md exists
    await expect(badge).toHaveAttribute('data-doc-status', 'empty');
    await expect(badge).toHaveText('Not created yet');
    await expect(studio.locator('[data-design="open-design-doc"]')).toHaveCount(0);

    // Open section, author a valid DESIGN.md (>= 400 UTF-8 bytes, >= 3 headings, philosophy + foundations + components), and save
    await docSection.locator('summary').click();
    const authoredDoc = [
      '# Studio Design Philosophy',
      '',
      'Our visual direction favors calm precision, unmistakable hierarchy, and disciplined restraint across every screen.',
      '',
      '## Foundations & Color Palette',
      '',
      'Every surface uses an 8px spacing rhythm, crisp 1px hairline borders, balanced contrast in light and dark modes, geometric headings, calm neutral body typography, and tabular numerals for metrics.',
      '',
      '## Components & Interaction States',
      '',
      'Buttons, cards, dialogs, and navigation controls share consistent elevation, hover tinting, keyboard focus rings, and predictable disabled states.',
    ].join('\n');
    await docInput.fill(authoredDoc);
    await expect(studio.locator('.design-status')).toContainText('Unsaved DESIGN.md');
    await studio.locator('[data-design="save-system"]').click();

    await expect(studio.locator('.design-system-status')).toHaveText('DESIGN.md saved.');
    await expect.poll(() => systemSaves(page).then((list: any[]) => list.length)).toBe(1);
    const firstSave = (await systemSaves(page))[0];
    expect(firstSave.expectedDesignDocModified).toBe(0);
    await expect(badge).toHaveAttribute('data-doc-status', 'ready');
    await expect(badge).toHaveText('Ready');
    const openDocBtn = studio.locator('[data-design="open-design-doc"]');
    await expect(openDocBtn).toBeVisible();

    // Clicking "Open DESIGN.md" in Design Studio opens DESIGN.md in PandaCode's file inspector
    await openDocBtn.click();
    await expect(page.locator('#file-panel')).toBeVisible();
    await expect(page.locator('#file-view')).toHaveAttribute('data-path', 'DESIGN.md');
    await expect(page.locator('#file-view')).toContainText('Studio Design Philosophy');
    await expect(page.locator('#file-view')).toContainText('Foundations & Color Palette');

    // Close the floating file panel before editing tokens
    await page.locator('#file-panel [data-file-tab="close"]').click();
    await expect(page.locator('#file-panel')).toBeHidden();

    // Edit only a token and save: DESIGN.md must not be rewritten or sent
    const lightAccent = studio.locator('input[type="text"][data-token-theme="light"][data-token-key="accent"]');
    await lightAccent.fill('#1d4ed8');
    await studio.locator('[data-design="save-system"]').click();

    await expect.poll(() => systemSaves(page).then((list: any[]) => list.length)).toBe(2);
    const secondSave = (await systemSaves(page))[1];
    expect(secondSave.designDoc).toBeUndefined();
    await expect(studio.locator('.design-system-status')).toHaveText('Tokens and constitution saved.');
    await expect(badge).toHaveAttribute('data-doc-status', 'ready');
    await expect(docInput).toHaveValue(authoredDoc);

    // Verify token-only save when DESIGN.md has a warning does not send empty/overwrite DESIGN.md
    await page.evaluate(() =>
      (window as any).__setDesignDoc('# Preserved Philosophy\n\n## Surfaces\n\nKeep crisp 1px hairlines and high readability in both light and dark themes.', {
        valid: true,
        warning: 'Simulated external warning',
      }),
    );
    const warning = docSection.locator('.design-doc-warning');
    await expect(warning).toHaveText('Simulated external warning');
    await expect(warning).not.toHaveAttribute('role', 'alert');
    const announcement = studio.locator('.design-announcement');
    await expect(announcement).toHaveText('Simulated external warning');
    await announcement.evaluate(el => {
      new MutationObserver(() => el.setAttribute('data-repeated', 'true')).observe(el, { childList: true });
    });
    await lightAccent.fill('#2563eb');
    await studio.locator('[data-design="save-system"]').click();
    await expect.poll(() => systemSaves(page).then((list: any[]) => list.length)).toBe(3);

    const thirdSave = (await systemSaves(page))[2];
    expect(thirdSave.designDoc).toBeUndefined();
    await expect(docInput).toContainText('Preserved Philosophy');
    await expect(announcement).not.toHaveAttribute('data-repeated');

    // Editing DESIGN.md with a non-unverified warning (e.g., hidden chars stripped) saves directly without repair prompt
    await docInput.fill(authoredDoc + '\n\nRefined after warning.');
    await studio.locator('[data-design="save-system"]').click();
    await expect.poll(() => systemSaves(page).then((list: any[]) => list.length)).toBe(4);
    const fourthSave = (await systemSaves(page))[3];
    expect(fourthSave.repairDesignDocUnverified).toBeUndefined();
    expect(fourthSave.expectedDesignDocModified).toBeGreaterThan(0);

    // An unverified DESIGN.md shows the Unverified badge, refuses unconfirmed saves in preview, updates confirmation ARIA/tooltips, never locks both buttons when switching confirmations, and repairs cleanly
    await page.evaluate(() =>
      (window as any).__setDesignDoc('', {
        unverified: true,
        warning: 'DESIGN.md must be UTF-8 text.',
      }),
    );
    await expect(badge).toHaveAttribute('data-doc-status', 'unverified');
    await expect(badge).toHaveText('Unverified');
    await expect(docSection.locator('.design-doc-warning')).toHaveText('DESIGN.md must be UTF-8 text.');

    // Direct preview save without repairDesignDocUnverified must refuse unconditionally
    const directRefusal = await page.evaluate(
      async ({ doc, projectId, sessionId }) => {
        const { invoke } = await import('/src/preview.ts');
        const route = { projectId, ...(sessionId ? { sessionId } : {}) };
        const system = (await invoke('design_system_read', route)) as { tokens: unknown; rules: string };
        try {
          await invoke('design_system_save', { ...route, tokens: system.tokens, rules: system.rules, designDoc: doc });
          return null;
        } catch (err) {
          return err instanceof Error ? err.message : String(err);
        }
      },
      { doc: authoredDoc, projectId: firstSave.projectId, sessionId: firstSave.sessionId },
    );
    expect(directRefusal).toContain('DESIGN.md conflict');

    await docInput.fill(authoredDoc);
    const saveBtn = studio.locator('[data-design="save-system"]');
    const extractBtn = studio.locator('[data-design="extract"]');
    const confirmBox = studio.locator('.design-extract-confirm');
    const cancelBtn = studio.locator('[data-design="cancel-extract"]');
    const confirmBtn = studio.locator('[data-design="confirm-extract"]');

    await saveBtn.click();
    await expect(confirmBox).toBeVisible();
    await expect(confirmBox).toHaveAttribute('aria-label', 'Repair DESIGN.md');
    await expect(confirmBox.locator('p')).toContainText('DESIGN.md could not be verified');
    await expect(cancelBtn).toHaveAttribute('aria-label', 'Keep current DESIGN.md');
    await expect(cancelBtn).toHaveAttribute('title', 'Keep current DESIGN.md');
    await expect(confirmBtn).toHaveAttribute('aria-label', 'Replace DESIGN.md');
    await expect(confirmBtn).toHaveAttribute('title', 'Replace DESIGN.md');
    await expect(saveBtn).toBeDisabled();
    await expect(extractBtn).toBeEnabled();

    // Switching from repair confirmation to extract confirmation updates ARIA/tooltips and re-enables Save system
    await extractBtn.click();
    await expect(confirmBox).toHaveAttribute('aria-label', 'Replace design system');
    await expect(cancelBtn).toHaveAttribute('aria-label', 'Keep current system');
    await expect(cancelBtn).toHaveAttribute('title', 'Keep current system');
    await expect(confirmBtn).toHaveAttribute('aria-label', 'Replace design system');
    await expect(confirmBtn).toHaveAttribute('title', 'Replace design system');
    await expect(extractBtn).toBeDisabled();
    await expect(saveBtn).toBeEnabled();

    // Switching back to Save system restores repair confirmation and re-enables Extract
    await saveBtn.click();
    await expect(confirmBox).toHaveAttribute('aria-label', 'Repair DESIGN.md');
    await expect(saveBtn).toBeDisabled();
    await expect(extractBtn).toBeEnabled();

    await confirmBtn.click();
    await expect.poll(() => systemSaves(page).then((list: any[]) => list.length)).toBe(6);
    const repairSave = (await systemSaves(page))[5];
    expect(repairSave.repairDesignDocUnverified).toBe(true);
    await expect(studio.locator('.design-system-status')).toHaveText('DESIGN.md saved.');
    await expect(badge).toHaveAttribute('data-doc-status', 'ready');
    await expect(badge).toHaveText('Ready');
  });

  test('Studio shows the sample philosophy first and preserves its unsaved draft after a partial commit', async ({ page }) => {
    await open(page, '/?designMode=exploring');
    await strip(page).getByRole('button', { name: 'Open Studio' }).click();
    await openStudioSystemTab(page);
    const studio = page.locator('#design-panel');
    const editor = studio.locator('.design-system-editor');
    const doc = editor.getByRole('textbox', { name: 'DESIGN.md philosophy' });
    const rules = editor.getByRole('textbox', { name: 'Design Constitution' });
    const token = editor.getByRole('textbox', { name: 'Light accent value' });
    const save = editor.getByRole('button', { name: 'Save system' });
    await expect(editor.locator('.design-doc-badge')).toHaveText('Ready');
    await expect(editor.locator('details').first()).toHaveAttribute('data-section', 'design-doc');

    await page.evaluate(() => (window as any).__setDesignDoc('# Draft philosophy'));
    await expect(editor.locator('.design-doc-badge')).toHaveText('Draft');
    await expect(editor.getByText(/Include at least 400 bytes, 3 Markdown headings/)).toBeVisible();
    const frameRoot = studio.locator('iframe').first().contentFrame().locator('html');
    await expect(frameRoot).toHaveAttribute('data-theme', /light|dark/);
    await studio.evaluate(root => {
      const artboard = root.querySelector('iframe')!.contentDocument!.documentElement;
      new MutationObserver(() => root.setAttribute('data-restyled', 'true'))
        .observe(artboard, { attributes: true, attributeFilter: ['data-theme'] });
    });
    const draft = '# My unsaved design philosophy';
    await doc.fill(draft);
    await rules.fill('Use tokens and named interaction states.');
    await expect(studio.locator('.design-status')).toContainText('Unsaved constitution & DESIGN.md');
    await expect(studio).not.toHaveAttribute('data-restyled');
    await token.fill('#2563eb');
    await expect(studio).toHaveAttribute('data-restyled', 'true');

    const latest = '# Concurrently published philosophy';
    await page.evaluate(doc => { (window as any).__partialDesignSave = doc; }, latest);
    await save.click();
    await expect(editor.locator('.design-system-status')).toContainText('Tokens and constitution saved, but DESIGN.md changed on disk.');
    await expect(studio.locator('.design-status')).toContainText('Unsaved DESIGN.md');
    await expect(doc).toHaveValue(draft);
    await expect(rules).toHaveValue('Use tokens and named interaction states.');
    await expect(token).toHaveValue('#2563eb');
    await editor.getByRole('button', { name: 'Compare latest' }).click();
    await expect(editor.getByRole('textbox', { name: 'Latest on disk' })).toHaveValue(latest);
    await expect(editor.getByRole('textbox', { name: 'Your draft' })).toHaveValue(draft);
    await editor.getByRole('button', { name: 'Save my draft over latest' }).click();
    await expect(editor.locator('.design-system-status')).toHaveText('DESIGN.md saved.');
    await expect(doc).toHaveValue(draft);
    const [first, retry] = await systemSaves(page);
    expect(retry.expectedModified).toBeGreaterThan(first.expectedModified ?? 0);
    expect(retry.expectedDesignDocModified).toBeGreaterThan(first.expectedDesignDocModified);
    expect(retry.designDoc).toBe(draft);
  });

  test('Studio compares and discards a DESIGN.md conflict without discarding token or constitution drafts', async ({ page }) => {
    await page.setViewportSize({ width: 860, height: 580 });
    await open(page, '/?designMode=exploring');
    await strip(page).getByRole('button', { name: 'Open Studio' }).click();
    const studio = page.locator('#design-panel');
    await studio.locator('.design-toolbar [data-design="full-view"]').click();
    await openStudioSystemTab(page);
    const editor = studio.locator('.design-system-editor');
    const doc = editor.getByRole('textbox', { name: 'DESIGN.md philosophy' });
    const docSection = editor.locator('.design-doc-section');
    const rules = editor.getByRole('textbox', { name: 'Design Constitution' });
    const token = editor.getByRole('textbox', { name: 'Light accent value' });
    const save = editor.getByRole('button', { name: 'Save system' });
    const status = editor.locator('.design-system-footer .design-system-status');
    await doc.fill('# My local philosophy draft');
    await token.fill('#2563eb');
    await rules.fill('Use a consistent type scale.');
    await docSection.locator('summary').click();
    const latest = '# Newer philosophy on disk';
    await page.evaluate(content => (window as any).__setDesignDoc(content), latest);
    await save.click();
    await expect(status).toContainText('DESIGN.md changed on disk.');

    const compare = status.getByRole('button', { name: 'Compare latest' });
    const overwrite = status.getByRole('button', { name: 'Save my draft over latest' });
    await expect(save).toBeDisabled();
    await expect(save).not.toHaveClass(/ds-btn-primary/);
    await expect(overwrite).toHaveClass(/ds-btn-primary/);
    await compare.click();
    const comparisonPanel = editor.locator('.design-doc-comparison');
    await expect(comparisonPanel).toBeVisible();
    await expect(save).toBeHidden();
    await expect(compare).toBeHidden();
    const compareDraft = comparisonPanel.getByRole('textbox', { name: 'Your draft' });
    const comparison = comparisonPanel.getByRole('textbox', { name: 'Latest on disk' });
    await expect(compareDraft).toHaveValue('# My local philosophy draft');
    await expect(comparison).toHaveValue(latest);
    await expect(compareDraft).toBeInViewport({ ratio: 0.95 });
    await expect(comparison).toBeInViewport({ ratio: 0.95 });
    await expect(overwrite).toBeInViewport({ ratio: 1 });
    await expect(status).toBeInViewport({ ratio: 1 });
    await comparisonPanel.getByRole('button', { name: 'Close comparison' }).click();
    await expect(comparisonPanel).toBeHidden();
    await expect(compare).toBeVisible();
    await expect(compare).toHaveAttribute('aria-expanded', 'false');

    const newest = '# Latest philosophy at discard time';
    await page.evaluate(content => (window as any).__setDesignDoc(content), newest);
    await status.getByRole('button', { name: 'Discard draft & load latest' }).click();
    await expect(doc).toHaveValue(newest);
    await expect(token).toHaveValue('#2563eb');
    await expect(rules).toHaveValue('Use a consistent type scale.');
    await expect(editor.locator('.design-system-unsaved')).toBeVisible();
    await save.click();
    await expect(editor.locator('.design-system-unsaved')).toBeHidden();
    const [, saved] = await systemSaves(page);
    expect(saved.designDoc).toBeUndefined();
    expect(saved.tokens.colors.light.accent).toBe('#2563eb');
    expect(saved.rules).toBe('Use a consistent type scale.');
  });

  test('extraction preserves the original revision of an unsaved DESIGN.md', async ({ page }) => {
    await open(page, '/?designMode=exploring');
    await strip(page).getByRole('button', { name: 'Open Studio' }).click();
    await openStudioSystemTab(page);
    const editor = page.locator('#design-panel .design-system-editor');
    const doc = editor.getByRole('textbox', { name: 'DESIGN.md philosophy' });
    await expect(editor.locator('.design-doc-badge')).toHaveText('Ready');
    await doc.fill('# Original local draft');
    await page.evaluate(() => (window as any).__setDesignDoc('# External edit before extraction'));
    await editor.getByRole('button', { name: 'Extract from repo' }).click();
    const confirm = editor.getByRole('button', { name: 'Replace design system' });
    await expect(confirm).toBeVisible();
    await confirm.click();
    await expect(editor.locator('.design-system-status')).toContainText('Unsaved DESIGN.md edits kept.');
    await expect(doc).toHaveValue('# Original local draft');
    await editor.getByRole('button', { name: 'Save system' }).click();
    await expect(editor.locator('.design-system-status')).toContainText('DESIGN.md changed on disk.');
    await editor.getByRole('button', { name: 'Discard draft & load latest' }).click();
    await expect(doc).toHaveValue('# External edit before extraction');
  });

  test('docked System footer is visible at 860×580 with layout recovery', async ({ page }) => {
    await page.setViewportSize({ width: 860, height: 580 });
    await open(page, '/?designMode=exploring');
    await page.evaluate(() => { (window as any).__corruptDesignLayout = true; });
    await strip(page).getByRole('button', { name: 'Open Studio' }).click();
    await openStudioSystemTab(page);
    const studio = page.locator('#design-panel');
    await expect(studio.locator('.design-layout-recovery')).toBeVisible();
    const editor = studio.locator('.design-system-editor');
    const save = editor.getByRole('button', { name: 'Save system' });
    const scroll = editor.locator('.design-system-scroll');
    const scrollTop = await scroll.evaluate(el => {
      el.scrollTop = 120;
      return el.scrollTop;
    });
    expect(scrollTop).toBeGreaterThan(0);
    await expect(save).toBeInViewport({ ratio: 1 });
    await save.click();
    const status = editor.locator('.design-system-status');
    await expect(status).toHaveText('Tokens and constitution saved.');
    await expect(save).toBeInViewport({ ratio: 1 });
    await expect(status).toBeInViewport({ ratio: 1 });
    await expect.poll(() => scroll.evaluate(el => el.scrollTop)).toBe(scrollTop);
  });

  test('reduced motion disables transitions and keyboard navigation handles arrows, Home/End, Tab wrap, and IME Escape', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await open(page, '/?designMode=exploring');

    // Reduced motion removes CSS transitions on Design Mode controls
    const durations = await page.evaluate(() => {
      const btn = document.querySelector<HTMLElement>('.composer-design-mode-button')!;
      const tog = document.querySelector<HTMLElement>('.design-mode-strip-toggle')!;
      return [getComputedStyle(btn).transitionDuration, getComputedStyle(tog).transitionDuration];
    });
    expect(durations).toEqual(['0s', '0s']);

    // Open popover via keyboard
    await button(page).focus();
    await page.keyboard.press('Enter');
    await expect(panel(page)).toBeVisible();
    await expect(toggle(page)).toBeFocused();

    // Shift+Tab wraps from first control (switch) to last control ("Turn on for new threads")
    await page.keyboard.press('Shift+Tab');
    await expect(panel(page).locator('.design-mode-new-threads')).toBeFocused();
    await page.keyboard.press('Tab');
    await expect(toggle(page)).toBeFocused();

    // ArrowRight / ArrowLeft / End / Home move roving focus inside segmented controls
    const var3 = option(page, 'variations', '3');
    await var3.focus();
    await expect(var3).toBeFocused();
    await page.keyboard.press('ArrowRight');
    await expect(option(page, 'variations', '4')).toBeFocused();
    await page.keyboard.press('End');
    await expect(option(page, 'variations', '5')).toBeFocused();
    await page.keyboard.press('Home');
    await expect(option(page, 'variations', '2')).toBeFocused();
    await page.keyboard.press('ArrowLeft');
    await expect(option(page, 'variations', '5')).toBeFocused();

    // Arrow keys also work on the After design segmented control
    const implBtn = option(page, 'implement', 'Implement');
    await implBtn.focus();
    await page.keyboard.press('ArrowRight');
    await expect(option(page, 'implement', 'Design only')).toBeFocused();
    await page.keyboard.press('ArrowLeft');
    await expect(implBtn).toBeFocused();

    // Escape during IME composition must be ignored (popover stays open)
    const imeKept = await page.evaluate(() => {
      const event = new KeyboardEvent('keydown', {
        key: 'Escape',
        isComposing: true,
        bubbles: true,
        cancelable: true,
      });
      document.activeElement!.dispatchEvent(event);
      return !event.defaultPrevented;
    });
    expect(imeKept).toBe(true);
    await expect(panel(page)).toBeVisible();

    // Normal Escape closes popover and restores focus to the trigger button
    await page.keyboard.press('Escape');
    await expect(panel(page)).toHaveCount(0);
    await expect(button(page)).toBeFocused();
  });

  test('paused or noticing strip surfaces Skip to implement and Accept & finish inline without opening the drawer', async ({ page }) => {
    await page.route('**/src/preview.ts*', async route => {
      const response = await route.fetch();
      const body = (await response.text()).replace(
        /case ['"]architect_get['"]:/,
        `case 'architect_get': { const team = architect.get(args.sessionId); if (team) { team.status = 'paused'; team.error = 'Design Mode requires more variation.'; if (team.designStatus) team.designStatus.notice = 'Paused: waiting for 1 more variation.'; } result = team; break; } case '__unused_architect_get__':`,
      );
      await route.fulfill({ response, body });
    });
    await page.goto('/?designMode=exploring');
    await expect(strip(page)).toBeVisible({ timeout: 30_000 });
    await expect(drawer(page)).toBeHidden();
    await expect(strip(page).locator('.design-mode-strip-notice')).toContainText('Paused: waiting for 1 more variation.');
    await expect(page.locator('#toast')).not.toContainText('Paused: waiting for 1 more variation.');

    const recovery = strip(page).locator('.design-mode-strip-recovery');
    await expect(recovery).toBeVisible();
    await expect(recovery.locator('[data-action="design-mode-advance"]')).toBeVisible();
    await expect(recovery.locator('[data-action="design-mode-accept"]')).toBeVisible();

    // Expanding the drawer does not duplicate escape-hatch buttons
    await drawerToggle(page).click();
    await expect(drawer(page)).toBeVisible();
    await expect(drawer(page).locator('[data-action="design-mode-advance"]')).toHaveCount(0);
    await expect(drawer(page).locator('[data-action="design-mode-accept"]')).toHaveCount(0);
  });

  test('Classic team setup carries Design Mode config through save while cancelling leaves Design Mode off', async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem('pandacode.teamClassic', 'true'));
    await open(page);
    await expect(page.getByRole('button', { name: 'Architect & workers', exact: true })).toBeVisible();
    await expect(button(page)).toHaveAccessibleName('Design mode: off');

    // Customize defaults while off, then turn on Design Mode -> opens Classic team setup
    await button(page).click();
    const newThreads = panel(page).getByLabel('Turn on for new threads');
    await expect(newThreads).toBeDisabled();
    await expect(panel(page).locator('.design-mode-new-note')).toBeVisible();
    await expect(panel(page).locator('.design-mode-new-note')).toContainText('Classic team setup');
    await option(page, 'variations', '4').click();
    await option(page, 'rounds', '3').click();
    await option(page, 'implement', 'Design only').click();
    await toggle(page).click();

    const setup = page.locator('.architect-setup-popover');
    await expect(setup).toBeVisible();
    await expect(panel(page)).toHaveCount(0);

    // Cancelling Classic team setup leaves both team and Design Mode off
    await setup.getByRole('button', { name: 'Close dialog' }).click();
    await expect(setup).toHaveCount(0);
    await expect(button(page)).toHaveAccessibleName('Design mode: off');
    await expect(button(page)).not.toHaveAttribute('data-on');
    await expect(strip(page)).toHaveCount(0);

    // Opening Design Mode again and saving Classic team setup enables Design Mode with the requested config
    await button(page).click();
    await toggle(page).click();
    await expect(setup).toBeVisible();
    await setup.getByRole('button', { name: 'Save setup' }).click();
    await expect(setup).toHaveCount(0);

    await expect(button(page)).toHaveAttribute('data-on', '');
    await expect(button(page)).toHaveAccessibleName('Design mode: on (4 variations · 3 rounds · Design only)');
    await expect(strip(page)).toBeVisible();
    await expect(strip(page)).toHaveAttribute('data-stage', 'waiting');
    await expect(strip(page).getByRole('button', { name: 'Open Studio' })).toBeVisible();
    await expect(strip(page).locator('[data-action="design-mode-open-doc"]')).toHaveCount(0);
    await drawerToggle(page).click();
    await expect(drawer(page)).toBeVisible();
    await expect(strip(page).locator('[data-action="design-mode-advance"], [data-action="design-mode-accept"]')).toHaveCount(0);
  });

  test('early Skip from foundation with no DESIGN.md marks DESIGN.md step as skipped rather than done', async ({ page }) => {
    await open(page, '/?designMode=philosophy');
    await expect(strip(page)).toHaveAttribute('data-stage', 'philosophy');
    await drawerToggle(page).click();
    await expect(strip(page).locator('[data-step="philosophy"]')).toHaveAttribute('data-step-state', 'active');

    await drawer(page).locator('[data-action="design-mode-advance"]').click();

    await expect(strip(page)).toHaveAttribute('data-stage', 'implementing');
    await expect(strip(page).locator('[data-step="philosophy"]')).toHaveAttribute('data-step-state', 'skipped');
    await expect(strip(page).locator('[data-step="philosophy"] .sr-only')).toHaveText(', skipped');
    await expect(strip(page).locator('[data-step="exploring"]')).toHaveAttribute('data-step-state', 'skipped');
    await expect(strip(page).locator('[data-step="refining"]')).toHaveAttribute('data-step-state', 'skipped');
    await expect(strip(page).locator('[data-step="implementing"]')).toHaveAttribute('data-step-state', 'active');
  });

  test('delayed Skip does not steal focus from Open Studio, while restoring focus if user stayed on Skip', async ({ page }) => {
    // Part 1: user moves focus to sibling Open Studio button inside the strip while Skip is in flight
    await open(page, '/?designMode=exploring');
    await page.evaluate(() => { (window as any).__holdDesignAdvance = true; });
    await drawerToggle(page).click();
    const skipBtn = drawer(page).getByRole('button', { name: 'Skip to implement' });
    await skipBtn.focus();
    await skipBtn.press('Enter');
    await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseDesignAdvance)).toBe('function');

    const openStudioBtn = strip(page).getByRole('button', { name: 'Open Studio' });
    await openStudioBtn.focus();
    await expect(openStudioBtn).toBeFocused();

    await page.evaluate(() => (window as any).__releaseDesignAdvance());
    await expect(strip(page)).toHaveAttribute('data-stage', 'implementing');
    await page.evaluate(() => new Promise(resolve =>
      requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(resolve))),
    ));
    await expect(openStudioBtn).toBeFocused();

    // Part 2: user stays on the disappearing Skip button -> focus restores to the strip toggle
    await page.evaluate(() => {
      (window as any).__holdDesignAdvance = true;
      (window as any).__releaseDesignAdvance = undefined;
      (window as any).__designModeSeed('exploring');
    });
    await expect(strip(page)).toHaveAttribute('data-stage', 'exploring');
    const skipBtn2 = drawer(page).getByRole('button', { name: 'Skip to implement' });
    await skipBtn2.focus();
    await skipBtn2.press('Enter');
    await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseDesignAdvance)).toBe('function');
    await page.evaluate(() => (window as any).__releaseDesignAdvance());
    await expect(strip(page)).toHaveAttribute('data-stage', 'implementing');
    await page.evaluate(() => new Promise(resolve =>
      requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(resolve))),
    ));
    await expect(drawerToggle(page)).toBeFocused();
  });

  test('strip toggle stays left-aligned, pairs status dot with state label, and worker model pills size responsively with clean title', async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 840 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await open(page, '/?designMode=exploring');
    await drawerToggle(page).click();

    // At 1280×840 wide rows display full model IDs like deepseek-v4-pro without truncation
    const deepseekPill = drawer(page).locator('.design-mode-worker-model', { hasText: 'deepseek-v4-pro' });
    await expect(deepseekPill).toBeVisible();
    await expect(deepseekPill).toHaveAttribute('title', 'deepseek · deepseek-v4-pro');
    const wideFit = await deepseekPill.evaluate(el => ({
      scrollWidth: el.scrollWidth,
      clientWidth: el.clientWidth,
    }));
    expect(wideFit.scrollWidth).toBeLessThanOrEqual(wideFit.clientWidth + 1);

    // Empty worker.model formats title cleanly without trailing " · "
    await page.evaluate(async () => {
      const { invoke } = await import('/src/preview.ts' as string);
      const team = await invoke('architect_get', { sessionId: 'session-1' });
      (window as any).__previewEmit('architect-event', {
        ...team,
        revision: team.revision + 1,
        workers: team.workers.map((w: any, i: number) => i === 0 ? { ...w, model: '' } : w),
      });
    });
    const firstPill = drawer(page).locator('.design-mode-worker-model').first();
    await expect(firstPill).toHaveText('claude');
    await expect(firstPill).toHaveAttribute('title', 'claude');

    // At 680×760 toggle stays left-aligned even when wrapped
    await page.setViewportSize({ width: 680, height: 760 });
    await expect(drawerToggle(page)).toHaveCSS('justify-content', 'flex-start');
    const checkLeadAndAlignment = () => strip(page).evaluate(el => {
      const tog = el.querySelector<HTMLElement>('.design-mode-strip-toggle')!;
      const lead = tog.querySelector<HTMLElement>('.design-mode-strip-lead')!;
      const dot = lead.querySelector<HTMLElement>('.design-mode-status-mark')!;
      const state = lead.querySelector<HTMLElement>('.design-mode-strip-state')!;
      const chips = tog.querySelector<HTMLElement>('.design-mode-strip-chips');
      const togRect = tog.getBoundingClientRect();
      const leadRect = lead.getBoundingClientRect();
      const dotRect = dot.getBoundingClientRect();
      const stateRect = state.getBoundingClientRect();
      const chipsRect = chips?.getBoundingClientRect() ?? null;
      return {
        justifyContent: getComputedStyle(tog).justifyContent,
        dotCenterY: dotRect.top + dotRect.height / 2,
        stateCenterY: stateRect.top + stateRect.height / 2,
        leadLeftOffset: leadRect.left - togRect.left,
        chipsWrappedLeftOffset: chipsRect && chipsRect.top >= leadRect.bottom - 1 ? chipsRect.left - togRect.left : null,
      };
    });
    const layout680 = await checkLeadAndAlignment();
    expect(layout680.justifyContent).toBe('flex-start');
    expect(Math.abs(layout680.dotCenterY - layout680.stateCenterY)).toBeLessThanOrEqual(4);
    expect(layout680.leadLeftOffset).toBeLessThanOrEqual(12);
    if (layout680.chipsWrappedLeftOffset !== null) {
      expect(layout680.chipsWrappedLeftOffset).toBeLessThanOrEqual(12);
    }

    // At narrow ~298px composer width, dot stays on the same row as the ellipsized state label, wrapped rows stay left-aligned, and worker labels remain readable
    await page.locator('#composer').evaluate(el => { (el as HTMLElement).style.width = '298px'; });
    const layoutNarrow = await checkLeadAndAlignment();
    expect(layoutNarrow.justifyContent).toBe('flex-start');
    expect(Math.abs(layoutNarrow.dotCenterY - layoutNarrow.stateCenterY)).toBeLessThanOrEqual(4);
    expect(layoutNarrow.leadLeftOffset).toBeLessThanOrEqual(12);
    if (layoutNarrow.chipsWrappedLeftOffset !== null) {
      expect(layoutNarrow.chipsWrappedLeftOffset).toBeLessThanOrEqual(12);
    }
    const narrowWorkerLabelWidth = await drawer(page).locator('.design-mode-worker-label:visible').first().evaluate(
      el => el.getBoundingClientRect().width,
    );
    expect(narrowWorkerLabelWidth).toBeGreaterThanOrEqual(80);
  });

  test('preview write_workspace_file and read_file enforce strict DESIGN.md stamp parity and non-JSON tab stamps never throw SyntaxError', async ({ page }) => {
    await open(page, '/?designMode=exploring');
    const parity = await page.evaluate(async () => {
      const { invoke } = await import('/src/preview.ts' as string);
      const route = { projectId: 'project-1', sessionId: 'session-1', path: 'DESIGN.md' };
      const newlineStamp = await invoke<string>('workspace_file_stamp', route);
      const [checkoutId, modStr] = newlineStamp.split('\n');
      const jsonStamp = JSON.stringify({ checkoutId, modified: Number(modStr) });

      // Both newline and JSON stamps validate in read_file
      const readNewline = await invoke<string>('read_file', { ...route, stamp: newlineStamp });
      const readJson = await invoke<string>('read_file', { ...route, stamp: jsonStamp });
      let badReadError = '';
      try {
        await invoke<string>('read_file', { ...route, stamp: 'garbage' });
      } catch (err) {
        badReadError = err instanceof Error ? err.message : String(err);
      }

      // Malformed non-empty stamps are rejected with DESIGN_DOC_CONFLICT even when expected matches
      const malformedErrors: string[] = [];
      for (const badStamp of ['garbage', `${checkoutId}\n${modStr}\nextra`, '{broken', `${checkoutId}\n0`]) {
        try {
          await invoke('write_workspace_file', { ...route, content: '# Should fail', expected: readNewline, stamp: badStamp });
          malformedErrors.push('OK');
        } catch (err) {
          malformedErrors.push(err instanceof Error ? err.message : String(err));
        }
      }

      // JSON stamp round-trips as JSON
      const nextJsonStamp = await invoke<string>('write_workspace_file', {
        ...route, content: '# JSON stamp write', expected: '', stamp: jsonStamp,
      });
      const parsedNextJson = JSON.parse(nextJsonStamp);

      // Newline stamp round-trips as newline
      const nextNewlineStamp = await invoke<string>('write_workspace_file', {
        ...route, content: '# Newline stamp write', expected: '', stamp: `${parsedNextJson.checkoutId}\n${parsedNextJson.modified}`,
      });

      // Absent DESIGN.md with absent stamp refuses instead of creating it
      (window as any).__setDesignDoc(null);
      let absentError = '';
      try {
        await invoke('write_workspace_file', { ...route, content: '# Should not create', expected: '' });
      } catch (err) {
        absentError = err instanceof Error ? err.message : String(err);
      }

      return {
        sameRead: readNewline === readJson && readNewline.length > 0,
        badReadError,
        malformedErrors,
        nextJsonValid: typeof parsedNextJson.checkoutId === 'string' && parsedNextJson.modified > Number(modStr),
        nextNewlineValid: /^[^\n]+\n[1-9]\d*$/.test(nextNewlineStamp),
        absentError,
      };
    });

    expect(parity.sameRead).toBe(true);
    expect(parity.badReadError).toContain('DESIGN.md changed while opening it');
    for (const msg of parity.malformedErrors) {
      expect(msg).toContain('DESIGN.md conflict');
    }
    expect(parity.nextJsonValid).toBe(true);
    expect(parity.nextNewlineValid).toBe(true);
    expect(parity.absentError).toBe('DESIGN.md does not exist.');

    // Renaming an open non-DESIGN.md tab to DESIGN.md and saving must never throw an uncaught SyntaxError
    const pageErrors: string[] = [];
    page.on('pageerror', err => pageErrors.push(err.message));
    await page.evaluate(() => (window as any).__setDesignDoc('# Existing DESIGN.md'));
    const explorer = page.getByRole('region', { name: 'File explorer', exact: true });
    if (!(await explorer.isVisible())) {
      await page.getByRole('button', { name: 'Toggle file explorer', exact: true }).click();
    }
    await expect(explorer).toBeVisible();
    const readmeBtn = explorer.locator('.file-row').getByRole('button', { name: 'README.md', exact: true });
    await expect(readmeBtn).toBeVisible();
    await readmeBtn.click();
    await expect(page.locator('#file-view')).toHaveAttribute('data-path', 'README.md');

    // Hold design_doc_read across the rename so Save runs while the remapped tab has no DESIGN.md JSON stamp yet
    await page.evaluate(() => { (window as any).__holdDesignDocRead = true; });
    await readmeBtn.click({ button: 'right' });
    await page.getByRole('menuitem', { name: 'Rename', exact: true }).click();
    const dialog = page.getByRole('dialog');
    await dialog.getByRole('textbox', { name: 'Name', exact: true }).fill('DESIGN.md');
    await dialog.getByRole('button', { name: 'Rename', exact: true }).click();
    await expect(page.locator('#dialog')).not.toBeVisible();
    await expect(page.locator('#file-view')).toHaveAttribute('data-path', 'DESIGN.md');

    await replaceEditor(page, 'DESIGN.md', '# Edited before reload completes');
    await page.locator('#file-view').getByRole('button', { name: 'Save', exact: true }).click();
    await expect(page.locator('#toast')).toContainText(/DESIGN\.md conflict/i);
    expect(pageErrors).toEqual([]);

    // Releasing the read and discarding loads the latest DESIGN.md with its valid stamp so subsequent saves succeed
    await page.evaluate(() => {
      (window as any).__holdDesignDocRead = false;
      (window as any).__releaseDesignDocRead?.();
    });
    await page.locator('#file-view').getByRole('button', { name: 'Discard', exact: true }).click();
    await expect(page.locator('#file-panel [contenteditable="true"]')).toContainText('Existing DESIGN.md');
    await replaceEditor(page, 'DESIGN.md', '# Clean save after rename reload');
    await page.locator('#file-view').getByRole('button', { name: 'Save', exact: true }).click();
    await expect(page.locator('#toast')).toContainText('File saved');
    expect(pageErrors).toEqual([]);
  });

  test('collapsed paused strip reserves #action-dock lane at 860×540 and 680×760 overlay inspector drops right margin with clean header dock', async ({ page }) => {
    await page.setViewportSize({ width: 860, height: 540 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await page.route('**/src/preview.ts*', async route => {
      const response = await route.fetch();
      const body = (await response.text()).replace(
        /case ['"]architect_get['"]:/,
        `case 'architect_get': { const team = architect.get(args.sessionId); if (team) { team.status = 'paused'; team.error = 'Design Mode requires more variation.'; if (team.designStatus) team.designStatus.notice = 'Paused: waiting for 1 more variation before refining.'; } result = team; break; } case '__unused_architect_get__':`,
      );
      await route.fulfill({ response, body });
    });
    await page.goto('/?designMode=exploring');
    await expect(strip(page)).toBeVisible({ timeout: 30_000 });
    await expect(drawer(page)).toBeHidden();
    await expect(strip(page).locator('.design-mode-strip-notice')).toBeVisible();
    await expect(strip(page).locator('.design-mode-strip-recovery')).toBeVisible();

    const dockClear = () => expect.poll(async () => {
      const [dock, progress, studioBtn] = await Promise.all([
        page.locator('#action-dock').boundingBox(),
        strip(page).boundingBox(),
        strip(page).getByRole('button', { name: 'Open Studio' }).boundingBox(),
      ]);
      if (!dock || !progress || !studioBtn) return false;
      const disjoint = (a: { x: number; y: number; width: number; height: number }, b: { x: number; y: number; width: number; height: number }) =>
        a.y + a.height <= b.y || b.y + b.height <= a.y || a.x + a.width <= b.x || b.x + b.width <= a.x;
      return disjoint(dock, progress) && disjoint(dock, studioBtn);
    }).toBe(true);

    // Collapsed paused strip at 860×540: zero overlap between #action-dock and .design-mode-strip / Open Studio
    await dockClear();
    const openStudio = strip(page).getByRole('button', { name: 'Open Studio' });
    await expect(openStudio).toBeInViewport({ ratio: 1 });
    await openStudio.click({ trial: true });

    // Full-row buttons suppress abrupt press snap (--press: 1)
    await expect(drawerToggle(page)).toHaveCSS('--press', '1');

    // 680×760 with overlay inspector open + Design Mode strip & drawer open:
    // .design-mode-strip drops right margin (0px), header dock is clean & never collides with transcript ("Workers 1 needs attention")
    await page.setViewportSize({ width: 680, height: 760 });
    await page.evaluate(async () => {
      const { invoke } = await import('/src/preview.ts' as string);
      const team = await invoke('architect_get', { sessionId: 'session-1' });
      (window as any).__previewEmit('architect-event', {
        ...team,
        status: 'running',
        revision: team.revision + 1,
        workers: team.workers.map((w: any, i: number) => i === team.workers.length - 1 ? { ...w, status: 'waiting' } : w),
      });
    });
    const inspector = page.locator('#inspector');
    await page.locator('#inspector-toggle').click();
    await expect(inspector).toBeVisible();
    await expect(strip(page)).toHaveCSS('margin-inline-end', '0px');
    await expect(page.locator('#action-dock')).toHaveCSS('position', 'relative');
    await dockClear();

    // Close overlay inspector to expand the drawer, then reopen overlay inspector and verify header dock layout
    await inspector.getByRole('button', { name: 'Hide inspector' }).click();
    await expect(inspector).toBeHidden();
    await drawerToggle(page).click();
    await expect(drawer(page)).toBeVisible();
    await page.locator('#inspector-toggle').click();
    await expect(inspector).toBeVisible();
    await expect(strip(page)).toHaveCSS('margin-inline-end', '0px');
    await expect(page.locator('#action-dock')).toHaveCSS('position', 'relative');
    await dockClear();

    const headerCheck = await page.evaluate(() => {
      const dock = document.querySelector<HTMLElement>('#action-dock')!.getBoundingClientRect();
      const transcriptEl = document.querySelector<HTMLElement>('#transcript')!;
      const transcript = transcriptEl.getBoundingClientRect();
      const hitAtDock = document.elementsFromPoint(dock.left + dock.width / 2, dock.top + dock.height / 2);
      const hitsTranscript = hitAtDock.some(el => el === transcriptEl || transcriptEl.contains(el));
      return {
        dockBottom: dock.bottom,
        transcriptTop: transcript.top,
        transcriptOverflowY: getComputedStyle(transcriptEl).overflowY,
        hitsTranscript,
      };
    });
    expect(headerCheck.transcriptTop).toBeGreaterThanOrEqual(headerCheck.dockBottom - 1);
    expect(headerCheck.transcriptOverflowY).toBe('auto');
    expect(headerCheck.hitsTranscript).toBe(false);

    // High-contrast mode removes outline from header-row #action-dock (matching <=650px behavior)
    await page.emulateMedia({ forcedColors: 'none', contrast: 'more' });
    await expect(page.locator('#action-dock')).toHaveCSS('outline-width', '0px');
  });

  test('settled Design uses one aligned summary and discloses history without overrides', async ({ page }) => {
    await page.setViewportSize({ width: 1800, height: 900 });
    await open(page, '/?designMode=complete');
    const summary = strip(page);
    await expect(summary).toHaveCount(1);
    await expect(drawerToggle(page)).toHaveAttribute('aria-expanded', 'false');
    await expect(summary.locator('.design-mode-steps')).toBeHidden();
    await expect(summary.locator('.design-mode-chip')).toHaveText(['4 models', '6 boards']);
    for (const name of ['Open Studio', 'Open DESIGN.md', 'Dismiss Design mode status']) {
      await expect(summary.getByRole('button', { name })).toBeInViewport({ ratio: 1 });
    }
    const layout = await summary.evaluate(el => {
      const form = el.closest('form')!.getBoundingClientRect();
      const mark = el.querySelector('.design-mode-status-mark')!.getBoundingClientRect();
      const end = el.querySelector('[data-action="design-mode-dismiss"]')!.getBoundingClientRect();
      return [el.getBoundingClientRect().height, mark.left - form.left, form.right - end.right].map(Math.round);
    });
    expect(layout).toEqual([36, 24, 18]);
    await drawerToggle(page).press('Enter');
    await expect(drawer(page)).toHaveAttribute('id', (await drawerToggle(page).getAttribute('aria-controls'))!);
    await expect(drawer(page).locator('.design-mode-steps')).toBeVisible();
    await expect(summary.locator('[data-action="design-mode-advance"], [data-action="design-mode-accept"]')).toHaveCount(0);
  });

  async function sizeComposer(page: Page, width: number) {
    // Keep the tray's container queries in sync with the real form.
    await page.locator('#composer-area').evaluate((area, width) => {
      const style = getComputedStyle(area);
      area.style.width = `${width + parseFloat(style.paddingLeft) + parseFloat(style.paddingRight)}px`;
    }, width);
    expect((await page.locator('#composer').boundingBox())!.width).toBe(width);
  }

  async function waitingWorker(page: Page, label: string) {
    await page.evaluate(async label => {
      const { invoke } = await import('/src/preview.ts' as string);
      const team = await invoke('architect_get', { sessionId: 'session-1' });
      (window as any).__previewEmit('architect-event', {
        ...team, status: 'running', revision: team.revision + 1,
        workers: team.workers.map((worker: any) => worker.name === label ? { ...worker, status: 'waiting' } : worker),
      });
    }, label);
    await expect(drawer(page).locator('.design-mode-worker', { hasText: label })).toContainText('Needs attention');
  }

  // Hit-test without scrolling. A Playwright click would bring a clipped control into view.
  async function checkFrame(page: Page, focused = false) {
    await expect.poll(() => page.evaluate(focused => {
      const problems: string[] = [];
      const rect = (selector: string) => document.querySelector(selector)!.getBoundingClientRect();
      const dock = rect('#action-dock');
      for (const selector of ['#prompt', '#composer .stop-button', '.composer-tray', ...(focused ? ['#composer :focus'] : [])]) {
        const el = document.querySelector(selector);
        if (!el) { problems.push(`missing ${selector}`); continue; }
        const r = el.getBoundingClientRect();
        if (r.left < 0 || r.right > innerWidth || r.top < 0 || r.bottom > innerHeight ||
            ![r.top + 2, r.bottom - 2].every(y => el.contains(document.elementFromPoint(r.left + r.width / 2, y)))) {
          problems.push(`${selector} clipped or covered at ${r.top}–${r.bottom}`);
        }
        if (dock.left < r.right && dock.right > r.left && dock.top < r.bottom && dock.bottom > r.top) {
          problems.push(`dock overlaps ${selector}`);
        }
      }
      const thread = rect('#transcript');
      if (thread.height < 40 || thread.bottom > rect('#composer').top + 1) problems.push('transcript squeezed');
      if (Math.round(rect('.composer-tray').height) !== 36) problems.push('tray height');
      return problems;
    }, focused)).toEqual([]);
  }

  for (const scale of [1, 1.6]) {
    for (const width of [617, 420, 360, 298]) {
      const theme = width === 617 || width === 360 ? 'dark' : 'light';
      test(`queue and expanded history share 860×540 at ${width}px, ${scale * 100}%, ${theme}`, async ({ page, browserName }) => {
        const tab = browserName === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab';
        await page.setViewportSize({ width: 860, height: 540 });
        await page.emulateMedia({ colorScheme: theme, reducedMotion: 'reduce' });
        await page.addInitScript(({ scale, theme }) => {
          localStorage.setItem('pandacode.uiScale', String(scale));
          localStorage.setItem('pandacode.theme', theme);
          if (theme === 'light') Object.assign(window, { __schedules: [], __scheduleRuns: [] });
        }, { scale, theme });
        await open(page, '/?designMode=exploring');
        await expect(page.locator('#wake-strip')).toBeVisible({ visible: theme === 'dark' });
        if (width !== 617) await sizeComposer(page, width);
        const prompt = page.locator('#prompt');
        const original = await prompt.elementHandle();
        const draft = 'Keep the editor aligned.';
        await prompt.fill(draft);
        await expect.poll(() => page.evaluate(() => localStorage.getItem('pandacode.draft:session-1'))).toContain(draft);
        expect(await prompt.evaluate(el => parseFloat(getComputedStyle(el).fontSize))).toBeCloseTo(16 * scale, 1);
        await drawerToggle(page).click();
        await waitingWorker(page, 'Warm paper variation');
        await page.evaluate(async () => {
          const { invoke } = await import('/src/preview.ts' as string);
          for (let i = 1; i <= 6; i++) {
            await invoke('queue_add', {
              sessionId: 'session-1', text: `Follow-up ${i}`,
              attachments: i === 3 ? [{ kind: 'path', path: 'src/main.ts' }] : [],
            });
          }
          await document.fonts.ready;
        });
        const rows = page.locator('#composer .queue-row');
        await expect(rows).toHaveCount(6);
        await expect(rows.nth(2).locator('.queue-attachments')).toHaveText('1');
        await expect(rows.getByRole('button', { name: /^Send now/ })).toHaveCount(6);
        await expect(page.locator('#composer [data-action="queue-steer"], #composer [data-action="steer"]')).toHaveCount(0);
        await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeEnabled();
        const form = page.locator('#composer');
        expect((await form.boundingBox())!.width).toBe(width);
        const queue = (await form.locator('.queue-panel').boundingBox())!;
        const history = (await form.locator('.design-mode-strip-slot').boundingBox())!;
        if (width > 614 && scale === 1) {
          expect(queue.x + queue.width).toBeLessThanOrEqual(history.x + 1);
          expect(queue.y).toBeCloseTo(history.y, 0);
        } else {
          expect(queue.y + queue.height).toBeLessThanOrEqual(history.y + 1);
        }
        await checkFrame(page);
        await expect(rows.nth(0)).toBeInViewport({ ratio: 0.99 });
        await expect(rows.nth(1)).toBeInViewport({ ratio: 0.99 });
        const notice = strip(page).locator('.design-mode-strip-notice');
        await expect(notice).toContainText(/Needs attention/i);
        await expect(notice).toContainText('Warm paper variation');
        await expect(notice).toBeInViewport({ ratio: 0.99 });
        await rows.first().focus();
        for (let i = 0; i < 6; i++) {
          if (i) await page.keyboard.press(tab);
          await expect(rows.nth(i)).toBeFocused();
          for (const action of ['queue-send-now', 'queue-edit', 'queue-remove']) {
            await page.keyboard.press(tab);
            await expect(rows.nth(i).locator(`[data-action="${action}"]`)).toBeFocused();
            if (i === 5) await checkFrame(page, true);
          }
        }
        await page.keyboard.press(tab);
        await expect(drawerToggle(page)).toBeFocused();
        await checkFrame(page, true);
        // A waiting worker leaves these actions in history, unlike a paused pipeline.
        for (const end of [
          drawer(page).locator('.design-mode-worker', { hasText: 'Warm paper variation' }),
          drawer(page).locator('[data-action="design-mode-advance"]'),
          drawer(page).locator('[data-action="design-mode-accept"]'),
          prompt, form.locator('.stop-button'), form.locator('.model-picker'), button(page), form.locator('.branch-chip'),
        ]) {
          for (let i = 0; i < 12 && !await end.evaluate(el => el === document.activeElement); i++) {
            await page.keyboard.press(tab);
            await checkFrame(page, true);
          }
          await expect(end).toBeFocused();
        }
        expect(await original.evaluate(el => el === document.querySelector('#prompt'))).toBe(true);
        await expect(prompt).toHaveValue(draft);
      });
    }
  }

  for (const width of [420, 360, 298, 890]) {
    // A 890px form needs a wider window than the 860px default.
    const viewport = width > 617 ? 1800 : 860;
    test(`expanded history keeps actions visible at ${width}px, 160%, ${viewport}×540`, async ({ page, browserName }) => {
      const tab = browserName === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab';
      await page.setViewportSize({ width: viewport, height: 540 });
      await page.emulateMedia({ reducedMotion: 'reduce' });
      await page.addInitScript(() => {
        localStorage.setItem('pandacode.uiScale', '1.6');
        Object.assign(window, { __schedules: [], __scheduleRuns: [] });
      });
      await open(page, '/?designMode=exploring');
      await expect(page.locator('#wake-strip')).toBeHidden();
      await sizeComposer(page, width);
      const prompt = page.locator('#prompt');
      await prompt.fill('Keep my draft.');
      await page.evaluate(async () => {
        const { invoke } = await import('/src/preview.ts' as string);
        for (const text of ['Follow-up 1', 'Follow-up 2']) await invoke('queue_add', { sessionId: 'session-1', text, attachments: [] });
        await document.fonts.ready;
      });
      const rows = page.locator('#composer .queue-row');
      await expect(rows).toHaveCount(2);
      await drawerToggle(page).click();
      await expect(drawer(page)).toBeVisible();
      await waitingWorker(page, 'Warm paper variation');
      const advance = drawer(page).locator('[data-action="design-mode-advance"]');
      const accept = drawer(page).locator('[data-action="design-mode-accept"]');
      await expect(advance).toHaveAccessibleName(/\S/);
      await expect(accept).toHaveAccessibleName(/\S/);
      // Measure before anything focuses or scrolls the actions: every target must be fully on screen and on top.
      const hidden = await page.evaluate(() => {
        const problems: string[] = [];
        const targets = [
          '#composer .design-mode-strip-notice',
          '#composer .design-mode-details [data-action="design-mode-advance"]',
          '#composer .design-mode-details [data-action="design-mode-accept"]',
          '#composer .queue-row:nth-child(1)', '#composer .queue-row:nth-child(2)',
        ];
        for (const selector of targets) {
          const el = document.querySelector(selector)!;
          const r = el.getBoundingClientRect();
          // Every scrolling ancestor must show the whole box.
          let clip = { top: 0, bottom: innerHeight, left: 0, right: innerWidth };
          for (let p = el.parentElement; p; p = p.parentElement) {
            if (getComputedStyle(p).overflowY === 'visible') continue;
            const b = p.getBoundingClientRect();
            clip = { top: Math.max(clip.top, b.top), bottom: Math.min(clip.bottom, b.bottom), left: Math.max(clip.left, b.left), right: Math.min(clip.right, b.right) };
          }
          const shown = Math.max(0, Math.min(r.bottom, clip.bottom) - Math.max(r.top, clip.top)) *
            Math.max(0, Math.min(r.right, clip.right) - Math.max(r.left, clip.left));
          if (shown / (r.width * r.height) < 0.99) problems.push(`${selector} ${Math.round(shown / (r.width * r.height) * 100)}% shown at ${r.top}–${r.bottom}`);
          const label = el.matches('button') ? el.textContent!.trim() : 'x';
          if (!label) problems.push(`${selector} lost its label`);
          for (const [x, y] of [[r.left + 3, r.top + 3], [r.right - 3, r.bottom - 3], [r.left + r.width / 2, r.top + r.height / 2]]) {
            if (!el.contains(document.elementFromPoint(x, y))) problems.push(`${selector} covered at ${x},${y}`);
          }
          if (el.matches('button') && r.height < 28) problems.push(`${selector} ${r.height}px tall`);
        }
        return problems;
      });
      expect(hidden).toEqual([]);
      await expect(strip(page).locator('.design-mode-strip-notice')).toContainText('Warm paper variation');
      await checkFrame(page);
      // History stays a real, nonzero, keyboard-reachable list ahead of the decisions.
      const groups = drawer(page).locator('.design-mode-groups');
      const room = await groups.evaluate(el => [el.clientHeight, el.scrollHeight, parseFloat(getComputedStyle(el).getPropertyValue('--type-meta')) * parseFloat(getComputedStyle(document.documentElement).fontSize)]);
      expect(room[0]).toBeGreaterThanOrEqual(room[2] - 1);
      expect(room[1]).toBeGreaterThan(room[0]);
      await drawerToggle(page).focus();
      for (let i = 0; i < 4 && !await groups.evaluate(el => el === document.activeElement); i++) await page.keyboard.press(tab);
      await expect(groups).toBeFocused();
      const workers = groups.locator('button:visible');
      const count = await workers.count();
      expect(count).toBeGreaterThan(0);
      await page.keyboard.press(tab);
      for (let i = 0; i < count; i++) {
        await expect(workers.nth(i)).toBeFocused();
        await checkFrame(page, true);
        await page.keyboard.press(tab);
      }
      await expect(advance).toBeFocused();
      await checkFrame(page, true);
      await page.keyboard.press(tab);
      await expect(accept).toBeFocused();
      await checkFrame(page, true);
      await expect(prompt).toHaveValue('Keep my draft.');
      await expect(rows).toHaveText([/Follow-up 1/, /Follow-up 2/]);
    });
  }

  test('a waiting setup worker reopens setup without stealing variation focus at 298px', async ({ page, browserName }) => {
    const tab = browserName === 'webkit' && process.platform === 'darwin' ? 'Alt+Tab' : 'Tab';
    await page.setViewportSize({ width: 860, height: 540 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await open(page, '/?designMode=exploring');
    await sizeComposer(page, 298);
    await drawerToggle(page).press('Enter');
    const setup = drawer(page).locator('.design-mode-setup-toggle');
    const first = drawer(page).locator('.design-mode-worker', { hasText: 'Author DESIGN.md' });
    const second = drawer(page).locator('.design-mode-worker', { hasText: 'Seed design tokens' });
    const variation = drawer(page).locator('.design-mode-worker', { hasText: 'Editorial grid variation' });
    await expect(first).toBeHidden();
    await setup.press('Enter');
    await page.keyboard.press(tab);
    await expect(first).toBeFocused();
    expect((await first.locator('.design-mode-worker-label').boundingBox())!.width).toBeGreaterThanOrEqual(80);
    await page.keyboard.press(tab);
    await expect(second).toBeFocused();
    await checkFrame(page, true);
    await setup.press('Enter');
    await expect(second).toBeHidden();
    await page.keyboard.press(tab);
    await expect(variation).toBeFocused();
    const id = await variation.getAttribute('data-worker-id');
    await waitingWorker(page, 'Author DESIGN.md');
    await expect(variation).toHaveAttribute('data-worker-id', id!);
    await expect(variation).toBeFocused();
    await checkFrame(page, true);
    for (const row of [second, first]) {
      await page.keyboard.press(`Shift+${tab}`);
      await expect(row).toBeFocused();
      await checkFrame(page, true);
    }
    await page.keyboard.press('Enter');
    await expect(page.locator('.architect-worker-detail')).toBeVisible();
    await expect(page.locator('.architect-assignment p')).toContainText('Author DESIGN.md');
  });

  test('narrow 298px composer worker rows keep marks, Needs attention, and model pills unclipped and readable', async ({ page }) => {
    await page.setViewportSize({ width: 680, height: 760 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await open(page, '/?designMode=exploring');
    await drawerToggle(page).click();
    await expect(drawer(page)).toBeVisible();

    await waitingWorker(page, 'Warm paper variation');

    const attentionRow = drawer(page).locator('.design-mode-worker', { hasText: 'Needs attention' });
    await expect(attentionRow).toBeVisible();
    await expect(attentionRow).toHaveCSS('justify-content', 'flex-start');
    await expect(attentionRow).toHaveCSS('--press', '1');

    // Narrow the composer to 298px and verify zero clipping and readable model pill width
    await page.locator('#composer').evaluate(el => { (el as HTMLElement).style.width = '298px'; });
    const metrics = await attentionRow.evaluate(row => {
      const r = row.getBoundingClientRect();
      const mark = row.querySelector<HTMLElement>('.design-mode-worker-mark')!.getBoundingClientRect();
      const label = row.querySelector<HTMLElement>('.design-mode-worker-label')!.getBoundingClientRect();
      const model = row.querySelector<HTMLElement>('.design-mode-worker-model')!.getBoundingClientRect();
      const status = row.querySelector<HTMLElement>('.design-mode-worker-status')!.getBoundingClientRect();
      return {
        rowLeft: r.left,
        rowRight: r.right,
        markLeft: mark.left,
        markRight: mark.right,
        markWidth: mark.width,
        labelWidth: label.width,
        modelLeft: model.left,
        modelRight: model.right,
        modelWidth: model.width,
        modelTop: model.top,
        labelBottom: label.bottom,
        statusLeft: status.left,
        statusRight: status.right,
        statusWidth: status.width,
      };
    });
    expect(metrics.markLeft).toBeGreaterThanOrEqual(metrics.rowLeft - 1);
    expect(metrics.markWidth).toBeGreaterThanOrEqual(15);
    expect(metrics.labelWidth).toBeGreaterThanOrEqual(80);
    expect(metrics.modelWidth).toBeGreaterThanOrEqual(48);
    expect(metrics.modelLeft).toBeGreaterThanOrEqual(metrics.rowLeft - 1);
    expect(metrics.statusRight).toBeLessThanOrEqual(metrics.rowRight + 1);
    expect(metrics.modelRight).toBeLessThanOrEqual(metrics.statusLeft + 1);
    expect(metrics.modelTop).toBeGreaterThanOrEqual(metrics.labelBottom - 2);
  });

  test('expanded worker drawer keeps #prompt and .composer-tray inside the viewport at 1000×600 (Expanded Studio), 860×540, and 651×540', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });

    const assertComposerVisible = async (label: string) => {
      const box = await page.evaluate(() => {
        const prompt = document.querySelector<HTMLElement>('#prompt')!.getBoundingClientRect();
        const tray = document.querySelector<HTMLElement>('.composer-tray')!.getBoundingClientRect();
        const stripRect = document.querySelector<HTMLElement>('#composer .design-mode-strip')!.getBoundingClientRect();
        const composerRect = document.querySelector<HTMLElement>('#composer')!.getBoundingClientRect();
        return {
          innerHeight: window.innerHeight,
          composerWidth: composerRect.width,
          stripHeight: stripRect.height,
          promptTop: prompt.top,
          promptBottom: prompt.bottom,
          trayTop: tray.top,
          trayBottom: tray.bottom,
        };
      });
      expect(box.promptTop, `${label}: #prompt top >= 0`).toBeGreaterThanOrEqual(0);
      expect(box.promptBottom, `${label}: #prompt bottom <= innerHeight`).toBeLessThanOrEqual(box.innerHeight + 1);
      expect(box.trayTop, `${label}: .composer-tray top >= 0`).toBeGreaterThanOrEqual(0);
      expect(box.trayBottom, `${label}: .composer-tray bottom <= innerHeight`).toBeLessThanOrEqual(box.innerHeight + 1);
      return box;
    };

    // 1. 1000×600 with Expanded Studio (~298px composer)
    await page.setViewportSize({ width: 1000, height: 600 });
    await open(page, '/?designMode=refining');
    await strip(page).getByRole('button', { name: 'Open Studio' }).click();
    await expect(page.locator('#design-panel')).toBeVisible();
    const expandBtn = page.locator('#design-panel [data-design="expand"]');
    if (await expandBtn.isVisible()) {
      await expandBtn.click();
    } else {
      await page.locator('#design-panel .design-history-trigger').click();
      await page.locator('#design-panel .design-history-menu [data-menu="expand"]').click();
    }
    await expect(page.locator('.workspace')).toHaveClass(/design-studio-expanded/);
    await drawerToggle(page).click();
    await expect(drawer(page)).toBeVisible();
    const expanded1000 = await assertComposerVisible('1000×600 Expanded Studio');
    expect(expanded1000.composerWidth).toBeLessThanOrEqual(340);

    // 2. 860×540 with inspector closed
    const inspector = page.locator('#inspector');
    if (await inspector.isVisible()) {
      await inspector.getByRole('button', { name: 'Hide inspector' }).click();
      await expect(inspector).toBeHidden();
    }
    await page.setViewportSize({ width: 860, height: 540 });
    await expect(drawer(page)).toBeVisible();
    await assertComposerVisible('860×540 inspector closed');

    // 3. 651×540 with overlay inspector open
    await page.setViewportSize({ width: 651, height: 540 });
    await page.locator('#inspector-toggle').click();
    await expect(inspector).toBeVisible();
    await expect(drawer(page)).toBeVisible();
    await assertComposerVisible('651×540 overlay inspector open');
  });

  test('collapsed strip with long pause notice, recovery actions, and action error stays bounded and scrolls inside 1000×600 Expanded Studio, 860×540, and 651×540', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });

    const assertCollapsedBounded = async (label: string) => {
      const box = await page.evaluate(() => {
        const prompt = document.querySelector<HTMLElement>('#prompt')!.getBoundingClientRect();
        const tray = document.querySelector<HTMLElement>('.composer-tray')!.getBoundingClientRect();
        const stripEl = document.querySelector<HTMLElement>('#composer .design-mode-strip')!;
        const stripRect = stripEl.getBoundingClientRect();
        const composerRect = document.querySelector<HTMLElement>('#composer')!.getBoundingClientRect();
        return {
          innerHeight: window.innerHeight,
          composerWidth: composerRect.width,
          stripHeight: stripRect.height,
          stripClientHeight: stripEl.clientHeight,
          stripScrollHeight: stripEl.scrollHeight,
          stripOverflowY: getComputedStyle(stripEl).overflowY,
          promptTop: prompt.top,
          promptBottom: prompt.bottom,
          trayTop: tray.top,
          trayBottom: tray.bottom,
        };
      });
      expect(box.stripOverflowY, `${label}: strip overflow-y`).toBe('auto');
      expect(box.promptTop, `${label}: #prompt top >= 0`).toBeGreaterThanOrEqual(0);
      expect(box.promptBottom, `${label}: #prompt bottom <= innerHeight`).toBeLessThanOrEqual(box.innerHeight + 1);
      expect(box.trayTop, `${label}: .composer-tray top >= 0`).toBeGreaterThanOrEqual(0);
      expect(box.trayBottom, `${label}: .composer-tray bottom <= innerHeight`).toBeLessThanOrEqual(box.innerHeight + 1);
      return box;
    };

    // 1. 1000×600 with Expanded Studio (~298px composer): first verify normal short collapsed strip does not scroll
    await page.setViewportSize({ width: 1000, height: 600 });
    await open(page, '/?designMode=exploring', {
      architect_design_mode_advance: 'Could not skip to implement while variation workers are still holding artboard locks.',
    });
    await expect(drawer(page)).toBeHidden();
    const normalMetrics = await strip(page).evaluate(el => ({
      scrollHeight: el.scrollHeight,
      clientHeight: el.clientHeight,
    }));
    expect(normalMetrics.scrollHeight).toBeLessThanOrEqual(normalMetrics.clientHeight + 1);

    // Open Expanded Studio (~298px composer), then emit a long native pause notice (round_diversity_refusal)
    await strip(page).getByRole('button', { name: 'Open Studio' }).click();
    await expect(page.locator('#design-panel')).toBeVisible();
    const expandBtn = page.locator('#design-panel [data-design="expand"]');
    if (await expandBtn.isVisible()) {
      await expandBtn.click();
    } else {
      await page.locator('#design-panel .design-history-trigger').click();
      await page.locator('#design-panel .design-history-menu [data-menu="expand"]').click();
    }
    await expect(page.locator('.workspace')).toHaveClass(/design-studio-expanded/);

    await page.evaluate(async () => {
      const { invoke } = await import('/src/preview.ts' as string);
      const team = await invoke('architect_get', { sessionId: 'session-1' });
      (window as any).__previewEmit('architect-event', {
        ...team,
        status: 'paused',
        revision: team.revision + 1,
        designStatus: {
          ...team.designStatus,
          notice: 'Paused: Design Mode could not assign distinct models to all 3 variations in Round 1 (round_diversity_refusal). Enable an additional model provider, or choose Skip to implement or Accept & finish to continue without more variations.',
        },
      });
    });

    await expect(drawer(page)).toBeHidden();
    await expect(strip(page).locator('.design-mode-strip-notice')).toBeVisible();
    const recovery = strip(page).locator('.design-mode-strip-recovery');
    await expect(recovery.getByRole('button', { name: 'Skip to implement' })).toBeVisible();
    await expect(recovery.getByRole('button', { name: 'Accept & finish' })).toBeVisible();

    // Trigger an inline action error while the strip remains collapsed
    await recovery.getByRole('button', { name: 'Skip to implement' }).click();
    const errorLine = strip(page).locator('.design-mode-strip-error');
    await expect(errorLine).toContainText('Could not skip to implement');
    await expect(drawer(page)).toBeHidden();

    const expanded1000 = await assertCollapsedBounded('1000×600 Expanded Studio collapsed paused+error');
    expect(expanded1000.composerWidth).toBeLessThanOrEqual(340);
    expect(expanded1000.stripScrollHeight).toBeGreaterThan(expanded1000.stripClientHeight);

    // Strip scrolls cleanly down to reveal the error line inside its scroll container
    const scrolled = await strip(page).evaluate(el => {
      el.scrollTop = el.scrollHeight;
      const err = el.querySelector<HTMLElement>('.design-mode-strip-error')!.getBoundingClientRect();
      const box = el.getBoundingClientRect();
      return {
        scrollTop: el.scrollTop,
        errTop: err.top,
        errBottom: err.bottom,
        boxTop: box.top,
        boxBottom: box.bottom,
      };
    });
    expect(scrolled.scrollTop).toBeGreaterThan(0);
    expect(scrolled.errTop).toBeGreaterThanOrEqual(scrolled.boxTop - 1);
    expect(scrolled.errBottom).toBeLessThanOrEqual(scrolled.boxBottom + 1);

    // 2. 860×540 with inspector closed
    const inspector = page.locator('#inspector');
    if (await inspector.isVisible()) {
      await inspector.getByRole('button', { name: 'Hide inspector' }).click();
      await expect(inspector).toBeHidden();
    }
    await page.setViewportSize({ width: 860, height: 540 });
    await expect(drawer(page)).toBeHidden();
    await assertCollapsedBounded('860×540 collapsed paused+error');

    // 3. 651×540 with overlay inspector open
    await page.setViewportSize({ width: 651, height: 540 });
    await page.locator('#inspector-toggle').click();
    await expect(inspector).toBeVisible();
    await expect(drawer(page)).toBeHidden();
    await assertCollapsedBounded('651×540 overlay inspector open collapsed paused+error');
  });

  test('cold Open Studio from Design Mode strip transfers focus into Studio viewport once mounted and does not steal moved focus', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });

    // Hold the lazy design-canvas module so we can verify both the loading fallback focus and post-mount handoff
    let releaseStudio: (() => void) | undefined;
    let holdStudio = true;
    await page.route('**/src/design-canvas.ts*', async route => {
      if (holdStudio) {
        await new Promise<void>(resolve => { releaseStudio = resolve; });
      }
      await route.continue();
    });

    await open(page, '/?designMode=exploring');
    const designTab = page.locator('.inspector-tabs [data-action="tab-design"]');

    // 1. Cold open: focus lands on outer Design tab during lazy load, then transfers into #design-panel .design-viewport on mount
    await strip(page).locator('[data-action="design-mode-open-studio"]').click();
    await expect.poll(() => typeof releaseStudio).toBe('function');
    await expect(page.locator('#design-panel .design-loading')).toBeVisible();
    await expect(designTab).toBeFocused();

    holdStudio = false;
    releaseStudio!();
    const viewport = page.locator('#design-panel .design-viewport');
    await expect(viewport).toBeVisible({ timeout: 15_000 });
    await expect(viewport).toBeFocused();

    // 2. Cold open where user moves focus to #prompt before mount resolves: focus must stay on #prompt
    releaseStudio = undefined;
    holdStudio = true;
    await page.reload();
    await expect(strip(page)).toBeVisible({ timeout: 30_000 });

    await strip(page).locator('[data-action="design-mode-open-studio"]').click();
    await expect.poll(() => typeof releaseStudio).toBe('function');
    await expect(page.locator('#design-panel .design-loading')).toBeVisible();
    await expect(designTab).toBeFocused();

    const prompt = page.locator('#prompt');
    await prompt.focus();
    await expect(prompt).toBeFocused();

    holdStudio = false;
    releaseStudio!();
    await expect(viewport).toBeVisible({ timeout: 15_000 });
    await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
    await expect(prompt).toBeFocused();
  });

  test('strip state label carries a matching title tooltip across stages', async ({ page }) => {
    await page.setViewportSize({ width: 1000, height: 600 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await open(page, '/?designMode=exploring');

    const stateLabel = strip(page).locator('.design-mode-strip-state');
    await expect(stateLabel).toHaveText('Round 1 of 2 · exploring 2/3 variations');
    await expect(stateLabel).toHaveAttribute('title', 'Round 1 of 2 · exploring 2/3 variations');

    await page.evaluate(() => (window as any).__designModeSeed('refining'));
    await expect(stateLabel).toHaveText('Round 1 of 2 · refining philosophy');
    await expect(stateLabel).toHaveAttribute('title', 'Round 1 of 2 · refining philosophy');
  });

  test('popover segmented controls ignore modifier chords on arrow/Home/End keys while plain navigation works', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await open(page);
    await button(page).click();
    await expect(panel(page)).toBeVisible();

    const seg = panel(page).locator('[data-field="variations"]');
    const opt2 = seg.getByRole('button', { name: '2', exact: true });
    const opt3 = seg.getByRole('button', { name: '3', exact: true });
    const opt4 = seg.getByRole('button', { name: '4', exact: true });
    const opt5 = seg.getByRole('button', { name: '5', exact: true });

    await expect(opt3).toHaveAttribute('aria-pressed', 'true');
    await opt3.focus();
    await expect(opt3).toBeFocused();

    // Modifier chords must not preventDefault, hijack focus, or change the active segment
    for (const chord of [
      { key: 'ArrowRight', altKey: true },
      { key: 'ArrowRight', ctrlKey: true },
      { key: 'ArrowRight', metaKey: true },
      { key: 'Home', metaKey: true },
    ]) {
      const notPrevented = await opt3.evaluate((el, init) => {
        const event = new KeyboardEvent('keydown', { ...init, bubbles: true, cancelable: true });
        el.dispatchEvent(event);
        return !event.defaultPrevented;
      }, chord);
      expect(notPrevented, JSON.stringify(chord)).toBe(true);
      await expect(opt3).toBeFocused();
      await expect(opt3).toHaveAttribute('aria-pressed', 'true');
      await expect(opt3).toHaveAttribute('tabindex', '0');
    }

    for (const key of ['Alt+ArrowRight', 'Control+ArrowRight', 'Meta+ArrowRight', 'Meta+Home']) {
      await page.keyboard.press(key);
      await expect(opt3).toBeFocused();
      await expect(opt3).toHaveAttribute('aria-pressed', 'true');
    }

    // Plain ArrowRight / End / Home still rove focus cleanly
    await page.keyboard.press('ArrowRight');
    await expect(opt4).toBeFocused();
    await expect(opt4).toHaveAttribute('tabindex', '0');
    await expect(opt3).toHaveAttribute('tabindex', '-1');

    await page.keyboard.press('End');
    await expect(opt5).toBeFocused();
    await expect(opt5).toHaveAttribute('tabindex', '0');

    await page.keyboard.press('Home');
    await expect(opt2).toBeFocused();
    await expect(opt2).toHaveAttribute('tabindex', '0');
  });

  test('popover preserves roving tabindex across live team sync, lets Ctrl+Tab pass through, and worker labels carry title tooltips', async ({ page }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await open(page, '/?designMode=exploring');
    await button(page).click();
    await expect(panel(page)).toBeVisible();
    await expect(toggle(page)).toBeFocused();

    const varOpt3 = option(page, 'variations', '3');
    const varOpt4 = option(page, 'variations', '4');
    const roundsSelected = panel(page).locator('[data-field="rounds"] [aria-pressed="true"]');
    const implOn = option(page, 'implement', 'Implement');
    const implOff = option(page, 'implement', 'Design only');

    // Tab from the switch into Variations and arrow to an unpressed option
    await page.keyboard.press('Tab');
    await expect(varOpt3).toBeFocused();
    await expect(varOpt3).toHaveAttribute('aria-pressed', 'true');
    await page.keyboard.press('ArrowRight');
    await expect(varOpt4).toBeFocused();
    await expect(varOpt4).toHaveAttribute('aria-pressed', 'false');
    await expect(varOpt4).toHaveAttribute('tabindex', '0');
    await expect(varOpt3).toHaveAttribute('tabindex', '-1');

    // Trigger a live architect-event sync while focused on the unpressed Variations option
    const emitLiveSync = async (artboardCount: number) => {
      await page.evaluate(async count => {
        const { invoke } = await import('/src/preview.ts' as string);
        const team = await invoke('architect_get', { sessionId: 'session-1' });
        (window as any).__previewEmit('architect-event', {
          ...team,
          revision: team.revision + count,
          designStatus: { ...team.designStatus, artboardCount: count },
        });
      }, artboardCount);
      await expect(strip(page).locator('.design-mode-chip')).toHaveText(['3 models', `${artboardCount} boards`]);
    };

    await emitLiveSync(3);
    await expect(varOpt4).toBeFocused();
    await expect(varOpt4).toHaveAttribute('tabindex', '0');
    await expect(varOpt3).toHaveAttribute('tabindex', '-1');

    // Modified Tab chords and IME Tab events must not be trapped or prevented
    for (const chord of [
      { key: 'Tab', ctrlKey: true },
      { key: 'Tab', altKey: true },
      { key: 'Tab', metaKey: true },
      { key: 'Tab', isComposing: true },
    ]) {
      const notPrevented = await varOpt4.evaluate((el, init) => {
        const event = new KeyboardEvent('keydown', { ...init, bubbles: true, cancelable: true });
        el.dispatchEvent(event);
        return !event.defaultPrevented;
      }, chord);
      expect(notPrevented, JSON.stringify(chord)).toBe(true);
      await expect(varOpt4).toBeFocused();
      await expect(varOpt4).toHaveAttribute('tabindex', '0');
    }
    await page.keyboard.press('Control+Tab');
    await expect(varOpt4).toBeFocused();

    // Plain Tab advances to the next segmented group instead of jumping back to the top switch
    await page.keyboard.press('Tab');
    await expect(roundsSelected).toBeFocused();
    await expect(toggle(page)).not.toBeFocused();

    // Same roving tabindex preservation for the After design (implement) segmented group
    await page.keyboard.press('Tab');
    await expect(implOn).toBeFocused();
    await page.keyboard.press('ArrowRight');
    await expect(implOff).toBeFocused();
    await expect(implOff).toHaveAttribute('aria-pressed', 'false');
    await expect(implOff).toHaveAttribute('tabindex', '0');
    await expect(implOn).toHaveAttribute('tabindex', '-1');

    await emitLiveSync(4);
    await expect(implOff).toBeFocused();
    await expect(implOff).toHaveAttribute('tabindex', '0');
    await expect(implOn).toHaveAttribute('tabindex', '-1');

    await page.keyboard.press('Tab');
    await expect(panel(page).locator('[data-panel-action="open-doc"]')).toBeFocused();
    await expect(toggle(page)).not.toBeFocused();

    // Close popover and verify every worker drawer label carries a matching title tooltip
    await page.keyboard.press('Escape');
    await expect(panel(page)).toHaveCount(0);
    await drawerToggle(page).click();
    await expect(drawer(page)).toBeVisible();

    const workerLabels = await drawer(page).locator('.design-mode-worker-label').evaluateAll(nodes =>
      nodes.map(node => ({
        text: node.textContent?.trim() ?? '',
        title: node.getAttribute('title'),
      })),
    );
    expect(workerLabels.length).toBeGreaterThan(0);
    for (const item of workerLabels) {
      expect(item.text.length).toBeGreaterThan(0);
      expect(item.title).toBe(item.text);
    }
  });
});
