import { expect, test } from '@playwright/test';

const cases = [
  { label: 'light', colorScheme: 'light', stored: undefined, expected: 'light' },
  { label: 'dark', colorScheme: 'dark', stored: undefined, expected: 'dark' },
  { label: 'stored dark on light OS', colorScheme: 'light', stored: 'dark', expected: 'dark' },
  { label: 'stored light on dark OS', colorScheme: 'dark', stored: 'light', expected: 'light' },
  { label: 'unrecognised theme on light OS', colorScheme: 'light', stored: 'invalid', expected: 'light' },
  { label: 'unrecognised theme on dark OS', colorScheme: 'dark', stored: 'invalid', expected: 'dark' },
] as const;

for (const { label, colorScheme, stored, expected } of cases) {
  test(`launch field contrast before styles load (${label})`, async ({ page }) => {
    await page.emulateMedia({ colorScheme });
    if (stored !== undefined) await page.addInitScript(theme => localStorage.setItem('pandacode.theme', theme), stored);
    // Request main's stylesheet without starting the app; leave the browser canvas untouched.
    await page.route('**/src/main.ts*', route => route.fulfill({ contentType: 'text/javascript', body: "import '/src/styles.css';" }));
    let blockedStylesheets = 0;
    await page.route(/\.css(?:\?|$)/, route => { blockedStylesheets++; return route.abort(); });
    await page.goto('/', { waitUntil: 'load' });
    await expect.poll(() => blockedStylesheets, { message: 'main stylesheet was blocked' }).toBeGreaterThan(0);
    const composer = page.locator('#boot-composer');
    const field = page.locator('#boot-prompt');
    await expect(field).toBeVisible();
    await expect(composer).toHaveCSS('color-scheme', expected);
    await expect(field).toHaveCSS('color-scheme', expected);
    await field.fill('Readable launch text');
    const box = (await field.boundingBox())!;
    // Sample the actual painted background in the empty padding, including any ancestor/browser canvas.
    const pixel = await page.screenshot({ clip: { x: Math.floor(box.x + box.width - 2), y: Math.floor(box.y + 2), width: 1, height: 1 } });
    const contrast = await field.evaluate(async (node, png) => {
      const image = new Image();
      image.src = `data:image/png;base64,${png}`;
      await image.decode();
      const context = document.createElement('canvas').getContext('2d')!;
      context.drawImage(image, 0, 0);
      const background = [...context.getImageData(0, 0, 1, 1).data].slice(0, 3);
      const foreground = getComputedStyle(node).color.match(/[\d.]+/g)!.map(Number);
      const alpha = foreground[3] ?? 1;
      const luminance = (rgb: number[]) => rgb.map(value => value / 255)
        .map(value => value <= .04045 ? value / 12.92 : ((value + .055) / 1.055) ** 2.4)
        .reduce((sum, value, index) => sum + value * [.2126, .7152, .0722][index], 0);
      const ink = luminance(background.map((value, index) => foreground[index] * alpha + value * (1 - alpha)));
      const paper = luminance(background);
      return (Math.max(ink, paper) + .05) / (Math.min(ink, paper) + .05);
    }, pixel.toString('base64'));
    expect(contrast, 'text contrasts with the rendered field background').toBeGreaterThanOrEqual(4.5);
    await expect(field).toHaveValue('Readable launch text');
  });
}

for (const mode of ['light', 'dark', 'forced-colors'] as const) {
  test(`launch field shows a :focus-visible ring before styles load (${mode})`, async ({ page }) => {
    await page.emulateMedia({
      colorScheme: mode === 'dark' ? 'dark' : 'light',
      forcedColors: mode === 'forced-colors' ? 'active' : 'none',
    });
    await page.route('**/src/main.ts*', route => route.fulfill({ contentType: 'text/javascript', body: "import '/src/styles.css';" }));
    let blockedStylesheets = 0;
    await page.route(/\.css(?:\?|$)/, route => { blockedStylesheets++; return route.abort(); });
    await page.goto('/', { waitUntil: 'load' });
    await expect.poll(() => blockedStylesheets, { message: 'stylesheets were blocked' }).toBeGreaterThan(0);

    const field = page.locator('#boot-prompt');
    await expect(field).toBeVisible();
    await expect(field).toBeFocused();

    const ring = await field.evaluate(node => {
      const matchesFocusVisible = node.matches(':focus-visible');
      const style = getComputedStyle(node);
      const rgba = style.outlineColor.match(/[\d.]+/g)?.map(Number) ?? [];
      return {
        matchesFocusVisible,
        outlineStyle: style.outlineStyle,
        outlineWidth: parseFloat(style.outlineWidth),
        outlineOffset: parseFloat(style.outlineOffset),
        outlineAlpha: rgba[3] ?? 1,
      };
    });
    expect(ring.matchesFocusVisible).toBe(true);
    expect(ring.outlineStyle).toBe('solid');
    expect(ring.outlineWidth).toBeGreaterThanOrEqual(2);
    expect(ring.outlineOffset).toBeGreaterThanOrEqual(0);
    expect(ring.outlineAlpha).toBeGreaterThan(0);
  });
}
