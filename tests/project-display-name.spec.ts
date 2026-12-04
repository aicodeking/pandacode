import { expect, test, type Page } from '@playwright/test';

// Settings → General → Projects: a project can take an in-app display name, and clearing it
// restores the folder name. The folder path never changes.

async function openProjects(page: Page) {
  await page.goto('/');
  await expect(page.locator('.task-item.selected')).toBeVisible();
  await page.getByRole('button', { name: 'Settings' }).click();
  await page.getByRole('tab', { name: 'General', exact: true }).click();
  await expect(page.locator('#projects-settings .project-row').first()).toBeVisible();
}

const rows = (page: Page) => page.locator('#projects-settings .project-row');
const filterMenu = (page: Page) => page.getByRole('dialog', { name: 'Filter projects', exact: true });

test('a project display name can be renamed and cleared, keeping its folder path', async ({ page }) => {
  await openProjects(page);
  const first = rows(page).first();
  const folderName = (await first.locator('strong').textContent())!.trim();
  const path = (await first.locator('.project-path').textContent())!.trim();
  expect(path.split(/[\\/]/).filter(Boolean).pop()).toBe(folderName);

  // Rename trims the value and shows it in Settings.
  await first.getByRole('button', { name: 'Rename' }).click();
  await rows(page).first().locator('input[name="displayName"]').fill('  Workbench HQ  ');
  await rows(page).first().getByRole('button', { name: 'Save' }).click();
  await expect(rows(page).first().locator('strong')).toHaveText('Workbench HQ');
  await expect(rows(page).first().locator('.project-path')).toHaveText(path);

  // The rest of the app uses the same title: the project filter menu names it.
  await page.getByRole('button', { name: 'Back to the workspace' }).click();
  await page.locator('#project-filter').click();
  await expect(filterMenu(page).getByRole('menuitemradio', { name: 'Workbench HQ', exact: true })).toBeVisible();
  await page.keyboard.press('Escape');

  // Clearing with an empty value restores the folder name everywhere.
  await page.getByRole('button', { name: 'Settings' }).click();
  await page.getByRole('tab', { name: 'General', exact: true }).click();
  await rows(page).first().getByRole('button', { name: 'Rename' }).click();
  await rows(page).first().locator('input[name="displayName"]').fill('');
  await rows(page).first().getByRole('button', { name: 'Save' }).click();
  await expect(rows(page).first().locator('strong')).toHaveText(folderName);
  await expect(rows(page).first().locator('.project-path')).toHaveText(path);

  await page.getByRole('button', { name: 'Back to the workspace' }).click();
  await page.locator('#project-filter').click();
  await expect(filterMenu(page).getByRole('menuitemradio', { name: folderName, exact: true })).toBeVisible();
});

test('Use folder name clears a saved display name', async ({ page }) => {
  await openProjects(page);
  const first = rows(page).first();
  const folderName = (await first.locator('strong').textContent())!.trim();
  await first.getByRole('button', { name: 'Rename' }).click();
  await rows(page).first().locator('input[name="displayName"]').fill('Temporary');
  await rows(page).first().getByRole('button', { name: 'Save' }).click();
  await expect(rows(page).first().locator('strong')).toHaveText('Temporary');
  await rows(page).first().getByRole('button', { name: 'Rename' }).click();
  await rows(page).first().getByRole('button', { name: 'Use folder name' }).click();
  await expect(rows(page).first().locator('strong')).toHaveText(folderName);
});
