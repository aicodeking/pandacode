import { expect, test, type Page } from '@playwright/test';
import { readFileSync } from 'node:fs';

async function mount(page: Page, options: { appTheme?: 'light' | 'dark'; ready?: boolean; boardHtml?: string } = {}): Promise<void> {
  const {
    appTheme = 'light',
    ready = false,
    boardHtml = '<!doctype html><html><head><meta name="artboard-width" content="800"><meta name="color-scheme" content="dark"><style>body{margin:0;padding:40px;color:var(--color-text)}main{min-height:400px}h1{margin:0}#live{margin-top:24px}</style></head><body><main><h1 id="hero-title">Night release</h1><p id="live">Live paragraph</p></main></body></html>',
  } = options;
  const csp = JSON.parse(readFileSync('src-tauri/tauri.conf.json', 'utf8')).app.security.csp
    .replace("connect-src ipc: http://ipc.localhost", "connect-src 'self' ws: ipc: http://ipc.localhost");
  await page.route(url => new URL(url).pathname === '/', route => route.fulfill({
    contentType: 'text/html',
    body: `<!doctype html><html lang="en" data-theme="${appTheme}"${ready ? ' data-ready=""' : ''}><head><meta charset="UTF-8"><meta http-equiv="Content-Security-Policy" content="${csp}"><meta name="viewport" content="width=device-width,initial-scale=1"><link rel="stylesheet" href="/src/styles.css"><link rel="stylesheet" href="/src/ui-size.css"><link rel="stylesheet" href="/src/design-system.css"><link rel="stylesheet" href="/src/motion.css"><title>Design canvas visual fixture</title></head><body style="margin:0"><section id="design-panel" class="design-panel" aria-label="Design" style="position:fixed;inset:0;background:var(--bg)"></section></body></html>`,
  }));
  await page.goto('/');
  await page.evaluate(async ({ boardHtml }) => {
    const { mountDesignCanvas } = await import('/src/design-canvas.ts' as string);
    const { createPreviewDesign } = await import('/src/preview-design.ts' as string);
    const mock = createPreviewDesign();
    mock.deleteBoard('phone.html');
    mock.write('home.html', boardHtml);
    mock.setCommentsFile(JSON.stringify([
      { id: 'moved', artboard: 'home.html', selector: '#missing-target', bbox: { x: 80, y: 180, width: 160, height: 32 }, text: 'Moved pin comment', status: 'open', createdAt: 1, origin: 'desktop' },
      { id: 'live', artboard: 'home.html', selector: '#live', bbox: { x: 40, y: 96, width: 200, height: 28 }, text: 'Live pin comment', status: 'open', createdAt: 2, origin: 'desktop' },
    ]));
    const panel = mountDesignCanvas(document.querySelector('#design-panel'), {
      call: async (command: string, args: any) => {
        switch (command) {
          case 'design_list': return mock.list();
          case 'design_read': return mock.read(args.name, args.exact);
          case 'design_write': return mock.write(args.name, args.html, args.expectedModified, args.createOnly, args.place, args.placeNear, args.sessionId, args.restoreToken);
          case 'design_comments': return mock.comments();
          case 'design_save_comments': return mock.saveComments(args.comments, args.mutation, args.expectedModified);
          case 'design_delete': return mock.deleteBoard(args.name);
          case 'design_system_read': return mock.systemRead();
          case 'design_canvas_read': return mock.canvasRead();
          case 'design_canvas_save': return mock.canvasSave(args.canvas, args.updates, args.expectedModified);
          case 'design_canvas_repack': return mock.canvasRepack(args.measuredHeights, args.expectedModified);
          case 'design_audit': return mock.audit(args.name, args.exact);
          default: throw new Error(`Unexpected ${command}`);
        }
      },
      context: () => ({ projectId: 'project-1', sessionId: 'session-1' }),
      notify: () => {}, compose: () => {},
    });
    (window as any).__visualStudio = { panel, mock };
    panel.show();
  }, { boardHtml });
  await expect(page.frameLocator('iframe[title="home.html"]').locator('#hero-title')).toBeVisible();
  await expect(page.locator('#design-panel')).not.toHaveAttribute('data-switching', /.*/);
}

function parseRgb(color: string): [number, number, number] {
  const match = color.match(/rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)/);
  if (!match) throw new Error(`Unexpected color: ${color}`);
  return [Number(match[1]), Number(match[2]), Number(match[3])];
}

test.describe('Design canvas N21 dark text editor, moved-pin border, toast easing and gated pin preview', () => {
  test('transparent dark-preview artboard sets data-preview-theme=dark and color-scheme: dark on the in-place text editor', async ({ page }) => {
    const errors: string[] = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('console', message => { if (/Content Security Policy/i.test(message.text())) errors.push(message.text()); });
    await page.setViewportSize({ width: 1440, height: 800 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    // Mount under a light app shell to prove the editor follows the board's preview theme rather than the app's.
    await mount(page, { appTheme: 'light', ready: true });

    const studio = page.locator('#design-panel');
    const iframe = studio.locator('.design-board[data-board="home.html"] iframe');
    await expect(iframe).toHaveAttribute('data-preview-theme', 'dark');

    const titleBox = await page.frameLocator('iframe[title="home.html"]').locator('#hero-title').boundingBox();
    expect(titleBox).not.toBeNull();
    await page.mouse.dblclick(titleBox!.x + 12, titleBox!.y + 12);

    const editor = studio.locator('.design-text-editor');
    await expect(editor).toBeVisible();
    await expect(editor).toHaveAttribute('data-preview-theme', 'dark');

    const darkEditor = await page.evaluate(() => {
      const ed = document.querySelector<HTMLElement>('.design-text-editor')!;
      const frame = document.querySelector<HTMLIFrameElement>('.design-board[data-board="home.html"] iframe')!;
      const edStyle = getComputedStyle(ed);
      const frameStyle = getComputedStyle(frame);
      return {
        colorScheme: edStyle.colorScheme,
        backgroundColor: edStyle.backgroundColor,
        frameBackgroundColor: frameStyle.backgroundColor,
        color: edStyle.color,
      };
    });
    expect(darkEditor.colorScheme).toBe('dark');
    expect(darkEditor.backgroundColor).toBe(darkEditor.frameBackgroundColor);
    const [bgR, bgG, bgB] = parseRgb(darkEditor.backgroundColor);
    const [fgR, fgG, fgB] = parseRgb(darkEditor.color);
    expect(Math.max(bgR, bgG, bgB)).toBeLessThan(80);
    expect(Math.min(fgR, fgG, fgB)).toBeGreaterThan(200);

    await page.keyboard.press('Escape');
    await expect(editor).toHaveCount(0);

    // Switching the board preview to Light switches the editor fallback back to light color-scheme.
    await studio.getByRole('button', { name: 'Light', exact: true }).click();
    await expect(iframe).toHaveAttribute('data-preview-theme', 'light');
    const lightTitleBox = await page.frameLocator('iframe[title="home.html"]').locator('#hero-title').boundingBox();
    expect(lightTitleBox).not.toBeNull();
    await page.mouse.dblclick(lightTitleBox!.x + 12, lightTitleBox!.y + 12);
    await expect(editor).toBeVisible();
    await expect(editor).toHaveAttribute('data-preview-theme', 'light');
    const lightEditor = await page.evaluate(() => {
      const ed = document.querySelector<HTMLElement>('.design-text-editor')!;
      const frame = document.querySelector<HTMLIFrameElement>('.design-board[data-board="home.html"] iframe')!;
      return {
        colorScheme: getComputedStyle(ed).colorScheme,
        backgroundColor: getComputedStyle(ed).backgroundColor,
        frameBackgroundColor: getComputedStyle(frame).backgroundColor,
      };
    });
    expect(lightEditor.colorScheme).toBe('light');
    expect(lightEditor.backgroundColor).toBe(lightEditor.frameBackgroundColor);
    await page.keyboard.press('Escape');
    expect(errors).toEqual([]);
  });

  test('moved-pin ::after border stays 1px at 50% zoom instead of scaling twice with --inverse', async ({ page }) => {
    const errors: string[] = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('console', message => { if (/Content Security Policy/i.test(message.text())) errors.push(message.text()); });
    await page.setViewportSize({ width: 1440, height: 800 });
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await mount(page, { appTheme: 'dark', ready: true });

    const studio = page.locator('#design-panel');
    const viewport = studio.locator('.design-viewport');
    const mark = studio.locator('.design-mark[data-comment="moved"]');
    await expect(mark).toHaveAttribute('data-pin-moved', '');

    // Set camera zoom to exact 50% (view.z = 0.5, --inverse = 2).
    await viewport.focus();
    await page.keyboard.press('ControlOrMeta+0');
    await expect(studio.locator('.design-zoom')).toHaveText('100%');
    await viewport.evaluate(el => {
      const box = el.getBoundingClientRect();
      el.dispatchEvent(new WheelEvent('wheel', {
        deltaY: 300 * Math.LN2,
        ctrlKey: true,
        clientX: box.left + box.width / 2,
        clientY: box.top + box.height / 2,
        bubbles: true,
        cancelable: true,
      }));
    });
    await expect(studio.locator('.design-zoom')).toHaveText('50%');

    const movedPinStyle = await mark.evaluate(el => {
      const world = el.closest<HTMLElement>('.design-world')!;
      const pseudo = getComputedStyle(el, '::after');
      return {
        inverse: world.style.getPropertyValue('--inverse').trim(),
        scale: pseudo.scale,
        borderTopWidth: pseudo.borderTopWidth,
        borderRightWidth: pseudo.borderRightWidth,
        borderBottomWidth: pseudo.borderBottomWidth,
        borderLeftWidth: pseudo.borderLeftWidth,
        borderTopStyle: pseudo.borderTopStyle,
        opacity: pseudo.opacity,
      };
    });
    expect(movedPinStyle).toEqual({
      inverse: '2',
      scale: '2',
      borderTopWidth: '1px',
      borderRightWidth: '1px',
      borderBottomWidth: '1px',
      borderLeftWidth: '1px',
      borderTopStyle: 'dashed',
      opacity: '0.75',
    });
    expect(errors).toEqual([]);
  });

  test('stage toast undo has 0s transition-delay and pin preview transitions gate on html[data-ready] and reduced motion', async ({ page }) => {
    const errors: string[] = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('console', message => { if (/Content Security Policy/i.test(message.text())) errors.push(message.text()); });
    await page.setViewportSize({ width: 1440, height: 800 });
    await page.emulateMedia({ reducedMotion: 'no-preference' });
    await mount(page, { appTheme: 'dark', ready: false });

    const studio = page.locator('#design-panel');
    const pin = studio.locator('.design-mark[data-comment="live"] > .design-pin');
    await expect(pin).toHaveAttribute('data-preview', 'Live pin comment');

    const readPinTransition = () => pin.evaluate(el => {
      const s = getComputedStyle(el, '::after');
      return {
        property: s.transitionProperty,
        durations: s.transitionDuration.split(',').map(part => part.trim()),
        delays: s.transitionDelay.split(',').map(part => part.trim()),
      };
    });

    // Before html[data-ready] (including when design-system.css's startup gate is removed), Studio's own rule keeps pin preview transitions off.
    await page.evaluate(() => {
      for (const sheet of document.styleSheets) {
        for (let i = sheet.cssRules.length - 1; i >= 0; i--) {
          const rule = sheet.cssRules[i];
          if (rule instanceof CSSStyleRule && rule.selectorText.includes('html:not([data-ready])')) {
            sheet.deleteRule(i);
          }
        }
      }
    });
    const coldResting = await readPinTransition();
    expect(coldResting.durations.every(d => d === '0s')).toBe(true);
    expect(coldResting.delays.every(d => d === '0s')).toBe(true);

    await pin.hover();
    const coldHovered = await readPinTransition();
    expect(coldHovered.durations.every(d => d === '0s')).toBe(true);
    expect(coldHovered.delays.every(d => d === '0s')).toBe(true);
    await page.mouse.move(10, 10);

    // Once html[data-ready] is set, pin preview transitions activate and toast undo transitions have 0s delay.
    await page.evaluate(() => document.documentElement.setAttribute('data-ready', ''));
    const readyResting = await readPinTransition();
    expect(readyResting.durations[0]).toBe('0.18s');
    expect(readyResting.delays).toEqual(['0s', '0.14s']);

    await pin.hover();
    const readyHovered = await readPinTransition();
    expect(readyHovered.durations).toEqual(['0.18s']);
    expect(readyHovered.delays).toEqual(['0s']);
    await page.mouse.move(10, 10);

    // Delete a comment to show the stage Undo toast and inspect its Undo button's transition.
    const movedRow = studio.locator('.design-comment[data-comment="moved"]');
    await movedRow.getByRole('button', { name: /^Delete comment/ }).click();
    const toast = studio.locator('.design-stage-toast');
    const undo = toast.locator('.design-stage-toast-undo');
    await expect(toast).toBeVisible();
    await expect(undo).toBeVisible();

    const undoTransition = await undo.evaluate(el => {
      const s = getComputedStyle(el);
      return {
        properties: s.transitionProperty.split(',').map(part => part.trim()),
        durations: s.transitionDuration.split(',').map(part => part.trim()),
        delays: s.transitionDelay.split(',').map(part => part.trim()),
        timings: s.transitionTimingFunction,
      };
    });
    expect(undoTransition.properties).toEqual(['background-color', 'scale']);
    expect(undoTransition.durations).toEqual(['0.12s', '0.12s']);
    expect(undoTransition.delays).toEqual(['0s', '0s']);

    // Reduced motion disables both pin preview (resting and hovered) and toast undo transitions even with html[data-ready].
    await page.emulateMedia({ reducedMotion: 'reduce' });
    expect((await readPinTransition()).property).toBe('none');
    await pin.hover();
    expect((await readPinTransition()).property).toBe('none');
    expect(await undo.evaluate(el => getComputedStyle(el).transitionProperty)).toBe('none');
    expect(errors).toEqual([]);
  });
});
