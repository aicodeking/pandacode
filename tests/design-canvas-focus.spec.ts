import { expect, test, type Locator, type Page } from '@playwright/test';
import { readFileSync } from 'node:fs';

async function mount(page: Page): Promise<void> {
  const csp = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8')).app.security.csp
    .replace("connect-src ipc: http://ipc.localhost", "connect-src 'self' ws: ipc: http://ipc.localhost");
  await page.route(url => new URL(url).pathname === '/', route => route.fulfill({
    contentType: 'text/html',
    body: `<!doctype html><html lang="en" data-theme="dark"><head><meta charset="UTF-8"><meta http-equiv="Content-Security-Policy" content="${csp}"><meta name="viewport" content="width=device-width,initial-scale=1"><link rel="stylesheet" href="/src/styles.css"><link rel="stylesheet" href="/src/ui-size.css"><link rel="stylesheet" href="/src/design-system.css"><link rel="stylesheet" href="/src/motion.css"><title>Design canvas focus fixture</title></head><body style="margin:0"><section id="design-panel" class="design-panel" aria-label="Design" style="position:fixed;inset:0;background:var(--bg)"></section></body></html>`,
  }));
  await page.goto('/');
  await page.evaluate(async () => {
    const { mountDesignCanvas } = await import('/src/design-canvas.ts' as string);
    const { createPreviewDesign } = await import('/src/preview-design.ts' as string);
    const mock = createPreviewDesign();
    mock.deleteBoard('phone.html');
    mock.write('home.html', '<!doctype html><html><head><meta name="artboard-width" content="800"><style>body{margin:0}main{height:4000px;position:relative}h1{margin:0}#middle{position:absolute;top:1900px;left:80px}#top{position:absolute;top:100px;left:80px}</style></head><body><main><h1>Long artboard</h1><p id="middle">Middle target</p><p id="top">Top target</p></main></body></html>');
    mock.setCommentsFile('[]');
    const panel = mountDesignCanvas(document.querySelector('#design-panel'), {
      call: async (command: string, args: any) => {
        const w = window as any;
        if (command === 'design_list' && w.__focusStudio?.failList) throw new Error(w.__focusStudio.failList);
        if (command === 'design_write' && w.__focusStudio?.holdWrite) await new Promise<void>(resolve => { w.__focusStudio.releaseWrite = resolve; });
        switch (command) {
          case 'design_list': return mock.list();
          case 'design_read': return mock.read(args.name, args.exact);
          case 'design_comments': return mock.comments();
          case 'design_save_comments': return mock.saveComments(args.comments, args.mutation, args.expectedModified);
          case 'design_delete': return mock.deleteBoard(args.name);
          case 'design_write': return mock.write(args.name, args.html, args.expectedModified, args.createOnly, args.place, args.placeNear);
          case 'design_rename': return mock.rename(args.name, args.newName, args.expectedModified);
          case 'design_system_read': return mock.systemRead();
          case 'design_canvas_read': return mock.canvasRead();
          case 'design_canvas_save': return mock.canvasSave(args.canvas, args.updates, args.expectedModified);
          case 'design_canvas_repack': return mock.canvasRepack(args.measuredHeights, args.expectedModified);
          case 'design_audit': return mock.audit(args.name, args.exact);
          default: throw new Error(`Unexpected ${command}`);
        }
      },
      context: () => ({ projectId: 'project-1', sessionId: 'session-1' }),
      isArchived: () => !!(window as any).__focusStudio?.archived,
      notify: () => {}, compose: () => {},
    });
    (window as any).__focusStudio = { panel, mock };
    panel.show();
  });
  await expect(page.frameLocator('iframe[title="home.html"]').getByRole('heading', { name: 'Long artboard' })).toBeVisible();
  await page.evaluate(() => (window as any).__focusStudio.panel.openFullView('home.html'));
  await expect(page.locator('#design-panel')).toHaveAttribute('data-full', 'true');
  await expect(page.locator('#design-panel')).not.toHaveAttribute('data-switching', /.*/);
  await page.evaluate(async () => {
    const { mock, panel } = (window as any).__focusStudio;
    mock.setCommentsFile(JSON.stringify([
      { id: 'middle', selector: '#middle', bbox: { x: 80, y: 1900, width: 140, height: 30 } },
      { id: 'top', selector: '#top', bbox: { x: 80, y: 100, width: 140, height: 30 } },
    ].map(c => ({ ...c, artboard: 'home.html', text: `${c.id} comment`, status: 'open', createdAt: 1, origin: 'desktop' }))));
    await panel.refresh();
  });
}

async function rect(locator: Locator) {
  const box = await locator.boundingBox();
  expect(box).not.toBeNull();
  return { ...box!, right: box!.x + box!.width, bottom: box!.y + box!.height };
}

test.describe('Design canvas Full View keyboard focus reveal', () => {
  for (const width of [860, 1440]) for (const reducedMotion of ['reduce', 'no-preference'] as const) {
    test(`Tab reveals an offscreen pin at ${width}px with ${reducedMotion} motion`, async ({ page, browserName }) => {
      const errors: string[] = [];
      page.on('pageerror', error => errors.push(error.message));
      await page.setViewportSize({ width, height: 700 });
      await page.emulateMedia({ reducedMotion });
      await mount(page);
      const studio = page.locator('#design-panel'), viewport = studio.locator('.design-viewport');
      const world = studio.locator('.design-world'), board = studio.locator('.design-board[data-board="home.html"]');
      const middle = studio.locator('.design-mark[data-comment="middle"] > .design-pin');
      const top = studio.locator('.design-mark[data-comment="top"] > .design-pin');
      const tab = browserName === 'webkit' ? 'Alt+Tab' : 'Tab';
      await expect(world).toHaveAttribute('data-full-focus', 'true');
      const before = await rect(board.locator('.design-board-body'));
      expect((await rect(middle)).y).toBeGreaterThan((await rect(viewport)).bottom);

      // The board's own Tab stop keeps its automatic first-screen framing.
      await viewport.focus();
      await page.keyboard.press(tab);
      await expect(board).toBeFocused();
      expect((await rect(board.locator('.design-board-body'))).y).toBeCloseTo(before.y, 0);
      for (let i = 0; i < 4 && !await middle.evaluate(el => el === document.activeElement); i++) await page.keyboard.press(tab);
      await expect(middle).toBeFocused();
      const visible = async (pin: Locator) => {
        const [p, v] = await Promise.all([rect(pin), rect(viewport)]);
        return p.x >= v.x && p.y >= v.y && p.right <= v.right && p.bottom <= v.bottom;
      };
      expect(await visible(middle), 'the focused pin is revealed immediately').toBe(true);
      // Reveal pans only as far as necessary, keeping zoom, horizontal framing and the active board.
      const after = await rect(board.locator('.design-board-body'));
      expect(after.width).toBeCloseTo(before.width, 0);
      expect(after.x).toBeCloseTo(before.x, 0);
      expect((await rect(viewport)).bottom - (await rect(middle)).bottom).toBeCloseTo(12, 0);
      await expect(world).toHaveAttribute('data-full-focus', 'true');
      await page.keyboard.press('ArrowRight');
      await expect(top).toBeFocused();
      expect(await visible(top), 'arrow navigation reveals the next pin immediately').toBe(true);
      await expect(world).toHaveAttribute('data-full-focus', 'true');
      expect(errors).toEqual([]);
    });
  }
});

test.describe('Design canvas N20 comment byte hints, pin preview glass and empty Layers role', () => {
  test('N20 comment and reply composers show a polite UTF-8 byte hint near/over 4,000 bytes and disable submit over the limit', async ({ page }) => {
    const errors: string[] = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.setViewportSize({ width: 1440, height: 800 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await mount(page);

    const studio = page.locator('#design-panel');
    await studio.getByRole('button', { name: 'Comment on an element' }).click();
    const targetBox = await page.frameLocator('iframe[title="home.html"]').locator('#top').boundingBox();
    expect(targetBox).not.toBeNull();
    await page.mouse.click(targetBox!.x + 10, targetBox!.y + 10);

    const form = studio.locator('form.design-new');
    const field = form.locator('#design-comment-text');
    const hint = form.locator('.design-comment-limit');
    const submit = form.locator('button[type="submit"]');
    await expect(field).toBeFocused();
    await expect(hint).toBeHidden();
    await expect(field).not.toHaveAttribute('aria-describedby', /.*/);
    await expect(submit).toBeEnabled();

    // Near the 4,000-byte limit: 1,900 × 'é' = 3,800 UTF-8 bytes -> 200 bytes left, muted tone, submit enabled.
    await field.fill('é'.repeat(1900));
    await expect(hint).toBeVisible();
    await expect(hint).toHaveText('200 bytes left');
    await expect(hint).toHaveAttribute('aria-live', 'polite');
    await expect(hint).not.toHaveAttribute('data-over', 'true');
    const hintId = await hint.getAttribute('id');
    expect(hintId).toBeTruthy();
    await expect(field).toHaveAttribute('aria-describedby', hintId!);
    await expect(submit).toBeEnabled();

    const tones = await hint.evaluate(el => {
      const mutedProbe = document.createElement('span');
      mutedProbe.style.color = 'var(--muted)';
      const dangerProbe = document.createElement('span');
      dangerProbe.style.color = 'var(--ds-danger)';
      el.parentElement!.append(mutedProbe, dangerProbe);
      const result = {
        near: getComputedStyle(el).color,
        muted: getComputedStyle(mutedProbe).color,
        danger: getComputedStyle(dangerProbe).color,
      };
      mutedProbe.remove();
      dangerProbe.remove();
      return result;
    });
    expect(tones.near).toBe(tones.muted);
    expect(tones.near).not.toBe(tones.danger);

    // Over the 4,000-byte limit: 3,000 × 'é' = 6,000 UTF-8 bytes (within 4,000 UTF-16 maxlength).
    await field.fill('é'.repeat(3000));
    await expect(hint).toBeVisible();
    await expect(hint).toHaveText('2000 bytes over the 4000-byte limit. Emoji and many non-Latin letters count as several bytes each.');
    await expect(hint).toHaveAttribute('data-over', 'true');
    await expect(field).toHaveAttribute('aria-describedby', hintId!);
    await expect(field).toHaveAttribute('aria-invalid', 'true');
    await expect(submit).toBeDisabled();
    expect(await hint.evaluate(el => getComputedStyle(el).color)).toBe(tones.danger);

    // Keyboard shortcut does not post while over the limit.
    await field.press('ControlOrMeta+Enter');
    await expect(form).toBeVisible();

    // Bringing the draft back to 4,000 bytes (2,000 × 'é') re-enables submit and clears the error state.
    await field.fill('é'.repeat(2000));
    await expect(hint).toHaveText('0 bytes left');
    await expect(hint).not.toHaveAttribute('data-over', 'true');
    await expect(field).not.toHaveAttribute('aria-invalid', /.*/);
    await expect(submit).toBeEnabled();
    await submit.click();
    await expect(form).toHaveCount(0);

    // Inline Reply composer: same live byte hint, aria-describedby, error tone and disabled submit over 4,000 bytes.
    const row = studio.locator('.design-comment[data-comment="top"]');
    await row.getByRole('button', { name: /^Reply to comment/ }).click();
    const inlineForm = row.locator('form.design-comment-inline');
    const replyField = inlineForm.getByRole('textbox', { name: 'Reply to comment' });
    const replyHint = inlineForm.locator('.design-comment-limit');
    const replySubmit = inlineForm.locator('button[type="submit"]');
    await expect(replyField).toBeFocused();
    await expect(replyHint).toBeHidden();
    await expect(replySubmit).toBeEnabled();

    await replyField.fill('é'.repeat(1950));
    await expect(replyHint).toBeVisible();
    await expect(replyHint).toHaveText('100 bytes left');
    const replyHintId = await replyHint.getAttribute('id');
    expect(replyHintId).toBeTruthy();
    await expect(replyField).toHaveAttribute('aria-describedby', replyHintId!);
    await expect(replySubmit).toBeEnabled();

    await replyField.fill('é'.repeat(3000));
    await expect(replyHint).toHaveText('2000 bytes over the 4000-byte limit. Emoji and many non-Latin letters count as several bytes each.');
    await expect(replyHint).toHaveAttribute('data-over', 'true');
    await expect(replyField).toHaveAttribute('aria-describedby', replyHintId!);
    await expect(replyField).toHaveAttribute('aria-invalid', 'true');
    await expect(replySubmit).toBeDisabled();
    expect(await replyHint.evaluate(el => getComputedStyle(el).color)).toBe(tones.danger);

    await replyField.fill('Concise reply');
    await expect(replyHint).toBeHidden();
    await expect(replyField).not.toHaveAttribute('aria-describedby', /.*/);
    await expect(replySubmit).toBeEnabled();
    await replySubmit.click();
    await expect(row).toContainText('Concise reply');

    // Inline Edit composer also enforces the live byte counter and disables Save over 4,000 bytes.
    await row.getByRole('button', { name: /^Edit comment/ }).click();
    const editField = inlineForm.getByRole('textbox', { name: 'Edit comment' });
    await editField.fill('é'.repeat(3000));
    await expect(replyHint).toHaveAttribute('data-over', 'true');
    await expect(replySubmit).toBeDisabled();
    await editField.press('Escape');
    expect(errors).toEqual([]);
  });

  test('N20 pin preview uses the shared Studio glass tokens and empty Layers removes role=tree until a board is active', async ({ page }) => {
    const errors: string[] = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.setViewportSize({ width: 1440, height: 800 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await mount(page);

    const studio = page.locator('#design-panel');
    const pin = studio.locator('.design-mark[data-comment="top"] > .design-pin');
    await expect(pin).toHaveAttribute('data-preview', /.*/);

    const measurePreviewGlass = () => pin.evaluate(el => {
      const pseudo = getComputedStyle(el, '::after');
      const probe = document.createElement('span');
      probe.style.cssText = 'background:var(--glass-bg);border:1px solid var(--glass-border);backdrop-filter:var(--glass-blur);-webkit-backdrop-filter:var(--glass-blur);box-shadow:var(--ds-shadow-card)';
      el.parentElement!.append(probe);
      const expected = getComputedStyle(probe);
      const readBlur = (s: CSSStyleDeclaration) => s.backdropFilter && s.backdropFilter !== 'none' ? s.backdropFilter : (s as any).webkitBackdropFilter ?? s.backdropFilter;
      const sample = {
        actual: [pseudo.backgroundColor, pseudo.borderTopColor, readBlur(pseudo), pseudo.boxShadow],
        expected: [expected.backgroundColor, expected.borderTopColor, readBlur(expected), expected.boxShadow],
      };
      probe.remove();
      return sample;
    });

    const glass = await measurePreviewGlass();
    expect(glass.actual).toEqual(glass.expected);

    await page.emulateMedia({ reducedMotion: 'reduce', contrast: 'more' });
    const highContrast = await pin.evaluate(el => {
      const s = getComputedStyle(el, '::after');
      return { blur: s.backdropFilter, webkitBlur: (s as any).webkitBackdropFilter ?? 'none', shadow: s.boxShadow };
    });
    expect([highContrast.blur, highContrast.webkitBlur, highContrast.shadow]).toEqual(['none', 'none', 'none']);
    await page.emulateMedia({ reducedMotion: 'reduce', contrast: 'no-preference' });

    // Active board: Layers rail has role="tree", aria-label="Artboard layers", and treeitem children.
    const tree = studio.locator('.design-layer-tree');
    await expect(tree).toHaveAttribute('role', 'tree');
    await expect(tree).toHaveAttribute('aria-label', 'Artboard layers');
    expect(await tree.locator('[role="treeitem"]').count()).toBeGreaterThan(0);

    // Empty state (no active board): role="tree" and aria-* tree attributes are removed while showing the hint.
    await page.evaluate(async () => {
      const { mock, panel } = (window as any).__focusStudio;
      mock.deleteBoard('home.html');
      await panel.refresh();
    });
    await expect(tree).toContainText('Select an artboard to explore its layers.');
    await expect(tree.locator('[role="treeitem"]')).toHaveCount(0);
    expect(await tree.evaluate(el => ({
      role: el.getAttribute('role'),
      aria: el.getAttributeNames().filter(name => name.startsWith('aria-')),
    }))).toEqual({ role: null, aria: [] });

    // Restoring an artboard restores role="tree" and aria-label="Artboard layers".
    await page.evaluate(async () => {
      const { mock, panel } = (window as any).__focusStudio;
      mock.write('home.html', '<!doctype html><html><head><meta name="artboard-width" content="800"></head><body><main><h1>Restored board</h1></main></body></html>');
      await panel.refresh();
    });
    await expect(tree).toHaveAttribute('role', 'tree');
    await expect(tree).toHaveAttribute('aria-label', 'Artboard layers');
    await expect(tree.locator('[role="treeitem"]').first()).toBeVisible();
    expect(errors).toEqual([]);
  });
});

test.describe('Design canvas N21 name dialog focus trap, read-only cues, row menu focus and the History tabpanel', () => {
  const FIX_READ_ONLY = 'This thread is archived and read-only, so the agent cannot be asked to fix its audit issues.';
  const FIX_UNVERIFIED = 'The design checkout could not be verified, so the agent cannot be asked to fix its audit issues.';

  test('N21 Tab stays inside the name dialog, and Escape with focus elsewhere closes it without leaving Full View', async ({ page }) => {
    const errors: string[] = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.setViewportSize({ width: 1440, height: 700 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await mount(page);
    const studio = page.locator('#design-panel');
    const dialog = studio.getByRole('dialog', { name: 'New artboard' });
    const field = dialog.getByRole('textbox'), cancel = dialog.getByRole('button', { name: 'Cancel' }), create = dialog.getByRole('button', { name: 'Create' });
    const newBoard = studio.locator('.design-toolbar [data-design="new"]');
    await newBoard.click();
    await expect(field).toBeFocused();
    // Tab walks the dialog's stops and wraps at its ends; the dialog stays open.
    for (const stop of [cancel, create, field, cancel]) { await page.keyboard.press('Tab'); await expect(stop).toBeFocused(); }
    await page.keyboard.press('Shift+Tab'); await expect(field).toBeFocused();
    await page.keyboard.press('Shift+Tab'); await expect(create).toBeFocused();
    await expect(dialog).toBeVisible();
    expect(await page.evaluate(() => document.activeElement?.closest('.design-name-field') !== null)).toBe(true);
    // Focus moved elsewhere while the field is open (a click on the canvas): Escape closes the field alone, and Full
    // View stays.
    await page.evaluate(() => document.querySelector<HTMLElement>('.design-viewport')!.focus());
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(studio).toHaveAttribute('data-full', 'true');
    await expect(studio.locator('.design-viewport')).toBeFocused();
    // A busy field (its write in flight) keeps Tab on its input; a tool pressed meanwhile moves focus to the canvas
    // while the field stays open, and Escape still closes it alone.
    await page.evaluate(() => { (window as any).__focusStudio.holdWrite = true; });
    await newBoard.click();
    await expect(field).toBeFocused();
    await field.press('Enter');
    await expect(create).toBeDisabled();
    await page.keyboard.press('Tab');
    await expect(field).toBeFocused();
    await studio.locator('.design-tool-dock [data-design="select"]').click();
    await expect(studio.locator('.design-viewport')).toBeFocused();
    await expect(dialog).toBeVisible();
    await page.keyboard.press('Escape');
    await expect(dialog).toHaveCount(0);
    await expect(studio).toHaveAttribute('data-full', 'true');
    await page.evaluate(() => (window as any).__focusStudio.releaseWrite());
    await expect(page.locator('.design-board[data-board="untitled.html"]')).toHaveCount(1);
    expect(errors).toEqual([]);
  });

  test('N21 leaving Full View closes an open name field, and a board created from the empty state takes focus', async ({ page }) => {
    const errors: string[] = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.setViewportSize({ width: 1440, height: 700 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await mount(page);
    const studio = page.locator('#design-panel'), empty = studio.locator('.design-empty');
    const dialog = studio.getByRole('dialog', { name: 'New artboard' }), field = dialog.getByRole('textbox');
    const newBoard = studio.locator('.design-toolbar [data-design="new"]');
    await newBoard.click();
    await expect(field).toBeFocused();
    // The host ends Full View (a thread switch, ⌘⇧B, the Design tab closing): the field goes with it.
    await page.evaluate(() => (window as any).__focusStudio.panel.exitFullView());
    await expect(dialog).toHaveCount(0);
    await expect(studio).toHaveAttribute('data-full', 'false');
    await expect(newBoard).toBeFocused();
    await page.evaluate(() => (window as any).__focusStudio.panel.openFullView('home.html'));
    await expect(studio).toHaveAttribute('data-full', 'true');
    await expect(studio).not.toHaveAttribute('data-switching', /.*/);
    // The empty state's New artboard: its button is hidden once the board exists, so focus follows the new board's row.
    await page.evaluate(async () => { const { mock, panel } = (window as any).__focusStudio; mock.deleteBoard('home.html'); await panel.refresh(); });
    await expect(empty).toContainText('Your next idea starts here');
    await empty.getByRole('button', { name: 'New artboard', exact: true }).click();
    await expect(field).toHaveValue('untitled');
    await field.press('Enter');
    await expect(page.locator('.design-board[data-board="untitled.html"]')).toHaveCount(1);
    await expect(empty).toBeHidden();
    await expect(studio.locator('[data-design="focus-board"][data-board="untitled.html"]')).toBeFocused();
    // Stacked Full View hides the rail: the canvas takes focus instead, never the page.
    await page.setViewportSize({ width: 600, height: 700 });
    await expect(studio.locator('.design-left-rail')).toBeHidden();
    await page.evaluate(async () => { const { mock, panel } = (window as any).__focusStudio; mock.deleteBoard('untitled.html'); await panel.refresh(); });
    await expect(empty).toContainText('Your next idea starts here');
    await empty.getByRole('button', { name: 'New artboard', exact: true }).click();
    await expect(field).toHaveValue('untitled');
    await field.press('Enter');
    await expect(page.locator('.design-board[data-board="untitled.html"]')).toHaveCount(1);
    await expect(studio.locator('.design-viewport')).toBeFocused();
    expect(errors).toEqual([]);
  });

  test('N21 an archived or unverified Studio offers no rename cues and a disabled fix-audit action with its reason', async ({ page }) => {
    const errors: string[] = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.setViewportSize({ width: 1440, height: 700 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await mount(page);
    const studio = page.locator('#design-panel');
    await page.evaluate(async () => {
      const { mock, panel } = (window as any).__focusStudio, original = mock.audit;
      mock.audit = (name: string) => ({ ...original(name), warnings: ['External assets are blocked.'] });
      mock.write('home.html', `${mock.read('home.html').html}\n<!-- audited revision -->`);
      await panel.refresh();
    });
    await studio.getByRole('tab', { name: 'Inspect' }).click();
    const fix = studio.locator('.design-inspect-audit [data-design="fix-audit"]');
    const row = studio.locator('[data-design="focus-board"][data-board="home.html"]');
    await expect(fix).toBeEnabled();
    await expect(fix).not.toHaveAttribute('aria-description', /.*/);
    await expect(row).toHaveAttribute('aria-keyshortcuts', 'F2 Shift+F10');
    await expect(row).toHaveAttribute('title', /F2 or right-click to rename$/);
    // Archived: the action stays, disabled, saying why; the row offers no rename shortcut or hint, and F2 does nothing.
    await page.evaluate(async () => { (window as any).__focusStudio.archived = true; await (window as any).__focusStudio.panel.refresh(); });
    await expect(studio.locator('.design-archive-status')).toBeVisible();
    await expect(fix).toBeDisabled();
    await expect(fix).toHaveText('Ask Agent to Fix Audit Issues');
    await expect(fix).toHaveAttribute('aria-description', FIX_READ_ONLY);
    await expect(fix).toHaveAttribute('title', FIX_READ_ONLY);
    await expect(row).not.toHaveAttribute('aria-keyshortcuts', /.*/);
    await expect(row).toHaveAttribute('title', /^home\.html · \d+px$/);
    await row.focus();
    await page.keyboard.press('F2');
    await page.keyboard.press('Shift+F10');
    await expect(studio.locator('.design-name-field, .design-row-menu:visible')).toHaveCount(0);
    // The empty canvas of an archived thread says it is read-only instead of inviting creation.
    await page.evaluate(async () => { const { mock, panel } = (window as any).__focusStudio; mock.deleteBoard('home.html'); await panel.refresh(); });
    const empty = studio.locator('.design-empty');
    await expect(empty).toContainText('This thread is archived and read-only, so no artboard can be created here.');
    await expect(empty).not.toContainText('Your next idea starts here');
    await expect(empty.getByRole('button', { name: 'New artboard', exact: true })).toBeDisabled();
    await expect(empty.getByRole('button', { name: 'Ask the agent', exact: true })).toBeDisabled();
    // Unarchived (the host flips the state without a re-read): the invitation and the cues come back.
    await page.evaluate(() => { const s = (window as any).__focusStudio; s.archived = false; s.panel.syncReadOnly(); });
    await expect(empty).toContainText('Your next idea starts here');
    await expect(empty).not.toContainText('archived and read-only');
    await expect(empty.getByRole('button', { name: 'New artboard', exact: true })).toBeEnabled();
    // An unverified checkout keeps its boards: the same action is off with its own reason, and its rows drop the cues too.
    await page.evaluate(async () => {
      const s = (window as any).__focusStudio;
      s.mock.write('home.html', '<!doctype html><html><head><meta name="artboard-width" content="800"></head><body><main><h1>Back</h1></main></body></html>');
      await s.panel.refresh();
    });
    await expect(row).toHaveCount(1);
    await expect(fix).toBeEnabled();
    await page.evaluate(async () => {
      const s = (window as any).__focusStudio;
      s.failList = 'The design checkout could not be verified.';
      await s.panel.refresh();
    });
    await expect(studio.locator('.design-status')).toHaveAttribute('aria-label', 'Artboards unavailable');
    await expect(fix).toBeDisabled();
    await expect(fix).toHaveAttribute('aria-description', FIX_UNVERIFIED);
    await expect(fix).toHaveAttribute('title', FIX_UNVERIFIED);
    await expect(row).not.toHaveAttribute('aria-keyshortcuts', /.*/);
    await expect(row).toHaveAttribute('title', /^home\.html · \d+px$/);
    expect(errors).toEqual([]);
  });

  test('N21 the row menu hands focus to the copy after Duplicate, and closes on a resize or a scrolled rail', async ({ page }) => {
    const errors: string[] = [];
    page.on('pageerror', error => errors.push(error.message));
    await page.setViewportSize({ width: 1440, height: 420 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await mount(page);
    const studio = page.locator('#design-panel'), rail = studio.locator('.design-left-rail');
    const home = studio.locator('[data-design="focus-board"][data-board="home.html"]');
    const menu = page.getByRole('menu', { name: 'home.html actions' });
    await home.click({ button: 'right' });
    await menu.getByRole('menuitem', { name: 'Duplicate home.html' }).click();
    await expect(menu).toBeHidden();
    await expect(page.locator('.design-board[data-board="home-copy.html"]')).toHaveCount(1);
    await expect(studio.locator('[data-design="focus-board"][data-board="home-copy.html"]')).toBeFocused();
    // A window resize closes the menu, focus back on its row.
    await home.focus();
    await page.keyboard.press('Shift+F10');
    await expect(menu).toBeVisible();
    await page.setViewportSize({ width: 1430, height: 420 });
    await expect(menu).toBeHidden();
    await expect(home).toBeFocused();
    // A scrolled rail moves the row the menu is anchored to: the menu closes the same way.
    await page.evaluate(async () => {
      const { mock, panel } = (window as any).__focusStudio;
      for (let i = 1; i <= 12; i++) mock.write(`extra-${i}.html`, `<h1>Extra ${i}</h1>`);
      await panel.refresh();
    });
    await expect(studio.locator('[data-design="focus-board"][data-board="extra-12.html"]')).toHaveCount(1);
    expect(await rail.evaluate(el => el.scrollHeight > el.clientHeight), 'the rail scrolls').toBe(true);
    await home.focus();
    await page.keyboard.press('Shift+F10');
    await expect(menu).toBeVisible();
    const box = (await rail.boundingBox())!;
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.wheel(0, 160);
    await expect.poll(() => rail.evaluate(el => el.scrollTop)).toBeGreaterThan(0);
    await expect(menu).toBeHidden();
    await expect(home).toBeFocused();
    expect(errors).toEqual([]);
  });

  test('N21 the History tabpanel can take the keyboard focus its rows fall back to', async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 700 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await mount(page);
    const studio = page.locator('#design-panel');
    await studio.getByRole('tab', { name: 'History' }).click();
    const panel = studio.locator('#design-tabpanel-history');
    await expect(panel).toHaveAttribute('tabindex', '-1');
    expect(await panel.evaluate(el => { el.focus(); return document.activeElement === el; })).toBe(true);
  });
});
