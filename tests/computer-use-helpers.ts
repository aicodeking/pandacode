/** Shared helpers for the computer-use specs (tests/computer-use-*.spec.ts). */
import { expect, type Page } from '@playwright/test';

/** `BUSY_GRACE_MS` in src/computer-busy.ts. */
export const BUSY_GRACE_MS = 1800;
export const prompt = (page: Page) => page.getByRole('textbox', { name: 'Message your coding agent' });
export const settings = (page: Page) => page.getByRole('region', { name: 'Settings', exact: true });
export const calls = (page: Page, command: string) => page.evaluate(name => ((window as any).__computerCalls ?? []).filter((c: any) => c.command === name).map((c: any) => c.args), command);
export const approval = (page: Page) => page.getByRole('dialog', { name: /wants to (use|read)/ });

/** The suite's boot timeout: a cold start at 4 workers can take longer than the 5 s expect default. */
export const BOOT_TIMEOUT = 20_000;
/** Opens the app once the composer is ready and the selected task (whose title the approval names) is loaded. */
export async function openApp(page: Page): Promise<void> {
  await page.goto('/');
  await expect(prompt(page)).toBeEnabled({ timeout: BOOT_TIMEOUT });
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Make search feel instant', { timeout: BOOT_TIMEOUT });
}

/** Computer use's UI loads after the first paint (main.ts `afterBootPaint`); the busy chip is its last installer. */
export const computerUiReady = (page: Page) => page.locator('.computer-busy-live').waitFor({ state: 'attached', timeout: BOOT_TIMEOUT });
/** main.ts listens for computer use events (preview flag `__computerUiArmed`); the first one loads the prompts and chip. */
export const computerUiArmed = (page: Page) => page.waitForFunction(() => (window as any).__computerUiArmed === true, null, { timeout: BOOT_TIMEOUT });
/** `openApp`, then installs computer use's prompts and chip and waits for them (specs that fire their events right away).
 *  Computer use is off in the preview, so main.ts would load them only on the first event or when it is turned on:
 *  the preview seam `__loadComputerUi` loads them with computer use still off. */
export async function openComputerApp(page: Page): Promise<void> {
  await openApp(page);
  await computerUiArmed(page);
  await page.evaluate(() => (window as any).__loadComputerUi());
  await computerUiReady(page);
  // Boot may focus the composer; approval specs expect nothing editable focused so Deny takes focus after the guard.
  await page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
}

export async function openComputerSettings(page: Page): Promise<void> {
  await openComputerApp(page);
  await page.keyboard.press('Meta+,');
  await settings(page).getByRole('tab', { name: 'Tools', exact: true }).click();
  await settings(page).getByRole('tab', { name: 'Computer use', exact: true }).click();
}

export const handoff = (page: Page) => page.getByRole('dialog', { name: /needs you$/ });

export const overlaps = (a: { x: number; y: number; width: number; height: number }, b: typeof a) =>
  a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height;

/** Records whether "Timed out" ever shows anywhere on the page from now on. */
export const watchTimedOut = (page: Page) => page.evaluate(() => {
  (window as any).__sawTimedOut = false;
  new MutationObserver(() => { if (document.body.textContent?.includes('Timed out')) (window as any).__sawTimedOut = true; })
    .observe(document.body, { childList: true, subtree: true, characterData: true });
});

export const sawTimedOut = (page: Page) => page.evaluate(() => (window as any).__sawTimedOut);

export const PAUSED = 'You stopped computer actions earlier, so Always allow is paused until you turn computer use off and on, or restart PandaCode.';

/** Holds the preview run so the task stays running and records every IPC call in `__heldCalls`. */
export async function holdRun(page: Page): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    const body = source.replace(marker, `(window.__heldCalls ??= []).push({ command, args: structuredClone(args) });
      if (command === 'send_message') { session(args.sessionId).status = 'running'; return; }
      switch (command) {`);
    await route.fulfill({ response, body });
  });
  await openApp(page);
  await prompt(page).fill('Build the feature');
  await prompt(page).press('Enter');
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
}

export const held = (page: Page, command: string) => page.evaluate(name => ((window as any).__heldCalls ?? []).filter((c: any) => c.command === name).map((c: any) => c.args), command);
