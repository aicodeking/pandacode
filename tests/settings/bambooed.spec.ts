import { expect, test, type Page } from '@playwright/test';

// The preview mocks `bambooed_*` (src/preview.ts): no browser opens and nothing reaches bambooed.ai.
test.use({ locale: 'en-US', timezoneId: 'UTC' });

async function openProviders(page: Page, query = '') {
  const errors: string[] = []; page.on('pageerror', error => errors.push(error.message));
  await page.goto(`/${query}`);
  const settings = page.getByRole('region', { name: 'Settings', exact: true });
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await settings.getByRole('tab', { name: 'Agents', exact: true }).click();
  await settings.getByRole('tab', { name: 'Providers', exact: true }).click();
  const card = page.locator('.bambooed-card');
  await expect(card).toBeVisible();
  return { card, errors };
}

test('Bambooed connects, waits for the browser, shows usage and disconnects', async ({ page }) => {
  const { card, errors } = await openProviders(page);
  await expect(card).toHaveAttribute('data-bambooed-state', 'disconnected');
  await expect(card.getByRole('heading', { name: 'Bambooed' })).toBeVisible();
  await expect(card).toContainText('Panda-1 for writing, PanDesign-1 for design');
  await expect(card.getByRole('status')).toHaveText('Not connected');
  const connect = card.getByRole('button', { name: 'Connect', exact: true });
  await expect(connect).toHaveClass(/ds-btn-primary/);
  await connect.click();

  await expect(card).toHaveAttribute('data-bambooed-state', 'waiting');
  await expect(card.getByRole('status')).toHaveText('Finish connecting in your browser…');
  await expect(card.getByRole('button', { name: 'Cancel', exact: true })).toBeVisible();
  await expect(card.getByRole('button', { name: 'Connect', exact: true })).toHaveCount(0);

  await expect(card).toHaveAttribute('data-bambooed-state', 'connected');
  await expect(card.getByRole('status')).toHaveText('Plus plan');
  await expect(card).toContainText('12,400 of 150,000');
  await expect(card).toContainText('$4.50');
  await card.getByRole('button', { name: 'Disconnect', exact: true }).click();
  await expect(card).toHaveAttribute('data-bambooed-state', 'disconnected');
  await expect(card.getByRole('button', { name: 'Connect', exact: true })).toBeVisible();
  expect(errors).toEqual([]);
});

test('Cancelling a Bambooed sign-in returns to Connect without an error', async ({ page }) => {
  const { card, errors } = await openProviders(page);
  await card.getByRole('button', { name: 'Connect', exact: true }).click();
  await card.getByRole('button', { name: 'Cancel', exact: true }).click();
  await expect(card).toHaveAttribute('data-bambooed-state', 'disconnected');
  await expect(card.getByRole('alert')).toHaveCount(0);
  // The preview's sign-in would have finished by now had Cancel not stopped it.
  await page.waitForTimeout(1800);
  await expect(card).toHaveAttribute('data-bambooed-state', 'disconnected');
  expect(errors).toEqual([]);
});

test('A connected Bambooed account opens straight to its usage', async ({ page }) => {
  const { card } = await openProviders(page, '?bambooed=connected');
  await expect(card).toHaveAttribute('data-bambooed-state', 'connected');
  await expect(card).toContainText('Requests this month');
  await expect(card.getByRole('button', { name: 'Disconnect', exact: true })).toBeVisible();
});

test('The Bambooed card shows PandaDive steps and follows each step live', async ({ page }) => {
  const { card, errors } = await openProviders(page, '?bambooed=connected');
  await expect(card).toHaveAttribute('data-bambooed-state', 'connected');
  const dive = card.locator('.ds-row', { hasText: 'PandaDive this month' });
  await expect(dive).toContainText('312 of 1,800 steps');
  await expect(card.locator('.ds-row', { hasText: 'Super Fast this month' })).toContainText('40 of 2,500 steps');
  await page.evaluate(() => (window as unknown as { __pandadiveStep: () => void }).__pandadiveStep());
  await expect(dive).toContainText('313 of 1,800 steps');
  expect(errors).toEqual([]);
});

test('PandaDive is offered under Local Models only while Bambooed is connected', async ({ page }) => {
  const picker = page.getByRole('dialog', { name: 'Harness and model', exact: true });
  const open = async () => {
    await page.locator('#model-picker-trigger').click();
    await picker.getByRole('tab', { name: /^Local Models/ }).click();
  };
  await page.goto('/');
  await open();
  await expect(picker.getByRole('option', { name: /PandaDive/ })).toHaveCount(0);
  await page.keyboard.press('Escape');

  await page.goto('/?bambooed=connected');
  await open();
  await expect(picker.getByRole('option', { name: /PandaDive Super Fast \(Bambooed\)/ })).toBeVisible();
  await picker.getByRole('option', { name: /^Local Models · PandaDive \(Bambooed\)/ }).click();
  await expect(picker).toBeHidden();
  await expect(page.locator('#model-picker-trigger')).toHaveAccessibleName(/PandaDive \(Bambooed\)/);
});
