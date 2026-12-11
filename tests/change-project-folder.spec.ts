import { expect, test, type Page } from '@playwright/test';

// Issue #644: a project can be moved or renamed on disk on purpose and repointed from inside
// PandaCode, through the same relink_project path as Files → "Locate folder…". The folder tests
// use the preview's fixed picker result: /Users/you/Projects/new-project.

async function open(page: Page, url = '/') {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: source.replace(marker, `
      (window.__relinks ??= []);
      if (command === 'relink_project') {
        if (window.__refuseRelink) throw new Error('That folder is not a project.');
        window.__relinks.push({ ...args });
      }
      switch (command) {
    `) });
  });
  await page.goto(url);
  await expect(page.locator('.task-item.selected')).toBeVisible();
}

async function openProjects(page: Page, url = '/') {
  await open(page, url);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await page.getByRole('tab', { name: 'General', exact: true }).click();
  await expect(page.locator('#projects-settings .project-row').first()).toBeVisible();
}

test('Change folder repoints the project at the picked folder', async ({ page }) => {
  await openProjects(page);
  const row = page.locator('#projects-settings [data-project="project-1"]');
  await expect(row.locator('.project-path')).toHaveText('/Users/you/Projects/orbit');

  await row.getByRole('button', { name: 'Change folder for orbit' }).click();
  await expect(row.locator('.project-path')).toHaveText('/Users/you/Projects/new-project');
  expect(await page.evaluate(() => (window as any).__relinks)).toEqual([
    { projectId: 'project-1', path: '/Users/you/Projects/new-project' },
  ]);
});

test('a native refusal is shown on the project row and the path stays put', async ({ page }) => {
  await openProjects(page);
  await page.evaluate(() => { (window as any).__refuseRelink = true; });
  const row = page.locator('#projects-settings [data-project="project-1"]');
  await row.getByRole('button', { name: 'Change folder for orbit' }).click();
  await expect(row.getByRole('alert')).toHaveText('That folder is not a project.');
  await expect(row.locator('.project-path')).toHaveText('/Users/you/Projects/orbit');
});

test('the project picker offers Change folder for a real project only', async ({ page }) => {
  await open(page);
  await page.locator('.new-task-button').click();
  await page.locator('#welcome-project').click();
  const picker = page.getByRole('dialog', { name: 'Choose project', exact: true });
  await expect(picker).toBeVisible();

  const noProjectRow = picker.locator('.project-menu-row', { hasText: 'No project' });
  await expect(noProjectRow.locator('.project-menu-change')).toHaveCount(0);

  const row = picker.locator('.project-menu-row', { hasText: 'pandacode' });
  await row.hover();
  await row.getByRole('button', { name: 'Change folder for pandacode' }).click();
  await expect(picker).toHaveCount(0);
  expect(await page.evaluate(() => (window as any).__relinks)).toEqual([
    { projectId: 'project-2', path: '/Users/you/Projects/new-project' },
  ]);
});

test('a chat project never offers Change folder, while a regular project does (#648)', async ({ page }) => {
  // ?sections adds a chat project (/Users/you/PandaCode Chats/chat-…), which relink_project refuses.
  await openProjects(page, '/?sections');
  await expect(page.locator('#projects-settings [data-project="sections-chat-project"]')).toHaveCount(0);
  await expect(page.locator('#projects-settings').getByRole('button', { name: /^Change folder for Chat$/ })).toHaveCount(0);
  await expect(page.locator('#projects-settings [data-project="project-1"]').getByRole('button', { name: 'Change folder for orbit' })).toBeVisible();
  await page.keyboard.press('Escape');

  await page.locator('.new-task-button').click();
  await page.locator('#welcome-project').click();
  const picker = page.getByRole('dialog', { name: 'Choose project', exact: true });
  await expect(picker).toBeVisible();
  await expect(picker.locator('[data-project-id="sections-chat-project"]')).toHaveCount(0);
  await expect(picker.locator('[data-relocate-project-id="sections-chat-project"]')).toHaveCount(0);
  await expect(picker.locator('.project-menu-row', { hasText: 'No project' }).locator('.project-menu-change')).toHaveCount(0);
  await expect(picker.locator('[data-relocate-project-id="project-1"]')).toHaveCount(1);
});
