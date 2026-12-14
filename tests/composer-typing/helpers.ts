import { expect, test, type Locator, type Page } from '@playwright/test';

/* Typing in the composer must not lay the pane out twice a keystroke: one line of plain text writes no height and reads
 * no layout after its first character, text added at the end writes only when the box grows, and every height stays
 * exactly the one a full measurement gives. */

// #boot-prompt deliberately uses 'Message your agent' before main.ts loads, while the adopted #prompt is 'Message your coding agent'.
export const prompt = (page: Page) => page.locator('#prompt').and(page.getByRole('textbox', { name: 'Message your coding agent', exact: true }));

/** Boot under a loaded run (two workers, a cold Vite transform of main.ts) can outlast the default 5 s expect timeout:
 *  the wait gets this allowance, and the test's own timeout grows by it so the steps after boot keep theirs. */
export const BOOT_TIMEOUT = 20_000;

export async function openComposer(page: Page): Promise<Locator> {
  test.info().setTimeout(test.info().timeout + BOOT_TIMEOUT);
  await page.goto('/');
  const field = prompt(page);
  await expect(field).toBeEnabled({ timeout: BOOT_TIMEOUT });
  await field.click();
  return field;
}
