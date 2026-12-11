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

test('project display names accept 80 Unicode code points and appear in schedule groups', async ({ page }) => {
  await openProjects(page);
  const first = rows(page).first();
  const name = '🚀'.repeat(71) + ' “R&D” <>';
  expect([...name]).toHaveLength(80);
  await first.getByRole('button', { name: 'Rename' }).click();
  const input = first.getByLabel('Display name');
  await input.fill(name + '!');
  await first.getByRole('button', { name: 'Save' }).click();
  await expect(first.getByRole('alert')).toHaveText('A project name can be at most 80 characters.');
  await input.fill(name);
  await first.getByRole('button', { name: 'Save' }).click();
  await expect(first.locator('strong')).toHaveText(name);

  await page.getByRole('tab', { name: 'Schedules', exact: true }).click();
  const schedules = page.getByRole('tabpanel', { name: 'Schedules' });
  await expect(schedules.getByRole('heading', { name, exact: true })).toBeVisible();
  await schedules.getByRole('button', { name: 'New schedule', exact: true }).click();
  await expect(schedules.getByLabel('Thread', { exact: true }).locator('optgroup').first()).toHaveAttribute('label', name);
});

test('the launcher displays and searches project display names from its snapshot', async ({ page }) => {
  const name = '🚀 R&D “North” <review>';
  await page.route('**/src/overlay-client.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const updated = source.replace(/name:\s*["']PandaCode["'],\s*path:\s*["']\/Projects\/PandaCode["']/, match => `${match}, displayName: ${JSON.stringify(name)}`);
    expect(updated).not.toBe(source);
    await route.fulfill({ response, body: updated });
  });
  await page.goto('/?view=launcher');
  await expect(page.getByRole('option', { name, exact: true })).toHaveCount(1);
  await expect(page.locator('.launcher-task').first()).toContainText(name);
  await page.getByRole('searchbox', { name: 'Search tasks' }).fill('R&D');
  await expect(page.locator('.launcher-task')).toHaveCount(4);
});

test('the Board heading, cards and task details use the project display name', async ({ page }) => {
  await openProjects(page);
  const first = rows(page).first();
  await first.getByRole('button', { name: 'Rename' }).click();
  await rows(page).first().locator('input[name="displayName"]').fill('Workbench HQ');
  await rows(page).first().getByRole('button', { name: 'Save' }).click();
  await expect(rows(page).first().locator('strong')).toHaveText('Workbench HQ');

  await page.getByRole('button', { name: 'Back to the workspace' }).click();
  await page.locator('#project-filter').click();
  await filterMenu(page).getByRole('menuitemradio', { name: 'Workbench HQ', exact: true }).click();
  await page.getByRole('button', { name: /^Workspace view: / }).click();
  await page.getByRole('menuitemradio', { name: 'Board', exact: true }).click();

  const board = page.getByRole('region', { name: 'Project board', exact: true });
  await expect(board.getByRole('heading', { level: 1 })).toHaveAccessibleName('Workbench HQ');
  await expect(board.locator('.board-project-filter>span')).toHaveText('Workbench HQ');
  await expect(board.locator('.board-card-meta', { hasText: 'Workbench HQ' }).first()).toBeVisible();
  await board.locator('.board-card-open').first().click();
  await expect(page.locator('.task-detail-project')).toContainText('Workbench HQ');
});
