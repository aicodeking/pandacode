import { expect, test, type Page } from '@playwright/test';

// A sidebar task's Project icon… menu chooses its project's icon: a color tile, one emoji, a
// picked image, or Automatic again. Preview mocks: src/preview-project-icons.ts. The sample
// project `pandacode` (session-4) has no icon of its own, so Automatic shows the letter tile.

const row = (page: Page) => page.locator('.task-item[data-id="session-4"]');
const rowIcon = (page: Page) => row(page).locator('.task-app-icon').first();
const taskMenu = (page: Page) => page.getByRole('dialog', { name: 'Task actions', exact: true });
const iconMenu = (page: Page) => page.getByRole('dialog', { name: 'Icon for pandacode', exact: true });
const calls = (page: Page) => page.evaluate(() => (window as any).__projectIconCalls ?? []);
// A minimal PNG signature with a little payload: the mock checks bytes like the native side.
const PNG = Buffer.from('89504e470d0a1a0a0000000d49484452', 'hex');

async function openIconMenu(page: Page): Promise<void> {
  await row(page).click({ button: 'right' });
  await taskMenu(page).getByRole('menuitem', { name: 'Project icon…', exact: true }).click();
  await expect(iconMenu(page)).toBeVisible();
}

test.beforeEach(async ({ page }) => {
  // The first load of a cold preview can take longer than the default budget.
  test.setTimeout(60_000);
  await page.goto('/');
  await expect(page.locator('.task-item[data-id="session-1"]')).toHaveAttribute('aria-current', 'page', { timeout: 20_000 });
  await expect(rowIcon(page)).toHaveClass(/task-app-default/);
});

test('project icon: a color, an emoji, an image, then Automatic again', async ({ page }) => {
  await openIconMenu(page);
  const menu = iconMenu(page);
  await expect(menu.getByRole('menuitem', { name: 'Automatic', exact: true })).toHaveAttribute('aria-current', 'true');
  await expect(menu.getByRole('group', { name: 'Color' }).getByRole('menuitem')).toHaveCount(10);

  // A color draws the letter tile natively; the row swaps its default tile for the image.
  await menu.getByRole('menuitem', { name: 'Indigo', exact: true }).click();
  await expect(menu).toHaveCount(0);
  await expect(rowIcon(page)).toHaveJSProperty('tagName', 'IMG');
  await expect(rowIcon(page)).toHaveAttribute('src', /^data:image\/svg\+xml;base64,/);
  expect(await calls(page)).toEqual([{ projectId: 'project-2', icon: { kind: 'color', value: '#3e63dd' } }]);
  await openIconMenu(page);
  await expect(iconMenu(page).getByRole('menuitem', { name: 'Indigo', exact: true })).toHaveAttribute('aria-current', 'true');

  // Emoji: a dialog takes one emoji; the native check refuses anything else and keeps it open.
  const colorTile = await rowIcon(page).getAttribute('src');
  await iconMenu(page).getByRole('menuitem', { name: 'Emoji…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Emoji for pandacode', exact: true });
  const field = dialog.getByRole('textbox', { name: 'Emoji', exact: true });
  await expect(field).toBeFocused();
  await field.fill('ab');
  await dialog.getByRole('button', { name: 'Save', exact: true }).click();
  await expect(dialog.getByRole('alert')).toHaveText('Choose a single emoji.');
  await expect(rowIcon(page)).toHaveAttribute('src', colorTile!);
  await field.fill('🐼');
  await field.press('Enter');
  await expect(dialog).toBeHidden();
  await expect(rowIcon(page)).not.toHaveAttribute('src', colorTile!);
  await openIconMenu(page);
  const emoji = iconMenu(page).getByRole('menuitem', { name: 'Emoji…', exact: true });
  await expect(emoji).toHaveAttribute('aria-current', 'true');
  await expect(emoji).toContainText('🐼');

  // An image: the browser preview reads the file and sends its bytes for the native check.
  const chooser = page.waitForEvent('filechooser');
  await iconMenu(page).getByRole('menuitem', { name: 'Choose image…', exact: true }).click();
  await (await chooser).setFiles({ name: 'icon.png', mimeType: 'image/png', buffer: PNG });
  await expect(rowIcon(page)).toHaveAttribute('src', `data:image/png;base64,${PNG.toString('base64')}`);
  await openIconMenu(page);
  await expect(iconMenu(page).getByRole('menuitem', { name: 'Choose image…', exact: true })).toHaveAttribute('aria-current', 'true');

  // Automatic goes back to the folder's own icon (none here: the letter tile).
  await iconMenu(page).getByRole('menuitem', { name: 'Automatic', exact: true }).click();
  await expect(rowIcon(page)).toHaveClass(/task-app-default/);
  expect((await calls(page)).map((call: { icon: { kind: string } | null }) => call.icon?.kind ?? null)).toEqual(['color', 'emoji', 'emoji', 'image', null]);
});

test('project icon: a file that is not an image is refused and the icon stays', async ({ page }) => {
  await openIconMenu(page);
  const chooser = page.waitForEvent('filechooser');
  await iconMenu(page).getByRole('menuitem', { name: 'Choose image…', exact: true }).click();
  await (await chooser).setFiles({ name: 'notes.png', mimeType: 'image/png', buffer: Buffer.from('not an image') });
  await expect(page.getByText('Choose a PNG, SVG or ICO image.')).toBeVisible();
  await expect(rowIcon(page)).toHaveClass(/task-app-default/);
});

test('project icon: Escape closes the emoji dialog without a change', async ({ page }) => {
  await openIconMenu(page);
  await iconMenu(page).getByRole('menuitem', { name: 'Emoji…', exact: true }).click();
  const dialog = page.getByRole('dialog', { name: 'Emoji for pandacode', exact: true });
  await dialog.getByRole('textbox', { name: 'Emoji', exact: true }).fill('🚀');
  await page.keyboard.press('Escape');
  await expect(dialog).toBeHidden();
  expect(await calls(page)).toEqual([]);
  await expect(rowIcon(page)).toHaveClass(/task-app-default/);
});
