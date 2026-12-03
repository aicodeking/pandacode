import { expect, test } from '@playwright/test';

for (const [blocker, reason] of [
  ['operation', 'Wait for the active operation in this folder to finish first.'],
  ['exit', 'A previous run in this folder is still shutting down. Try again.'],
]) {
  test(`a Turn check skipped by a checkout ${blocker} shows a neutral notice`, async ({ page }) => {
    await page.addInitScript(() => localStorage.setItem('pandacode.turnChecks', 'true'));
    await page.goto(`/?turn-checks=${blocker}`);
    await page.getByRole('button', { name: /^New task/ }).click();
    await expect(page.getByRole('heading', { name: /^What should we build in/ })).toBeVisible();
    const prompt = page.locator('#prompt');
    await prompt.fill('Finish this turn');
    await prompt.press('Enter');

    const toast = page.locator('#toast');
    await expect(toast.getByRole('status')).toHaveText(`Project checks skipped. ${reason}`);
    await expect(toast).toBeVisible();
    await expect(page.locator('#toast[data-danger], #toast[data-warn]')).toHaveCount(0);
  });
}
