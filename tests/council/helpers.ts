import { expect, type Page } from '@playwright/test';

export const button = (page: Page) => page.locator('.composer-council-button');
export const panel = (page: Page) => page.locator('.council-panel');
export const toggle = (page: Page) => panel(page).getByRole('switch', { name: 'Council' });
export const option = (page: Page, field: string, name: string) => panel(page).locator(`[data-field="${field}"]`).getByRole('button', { name, exact: true });

/** Records every architect_set_council; `refuse` makes the mock refuse a command, like a native error. */
export async function open(page: Page, url = '/', refuse: Record<string, string> = {}, delay = 0, delaySession = '', slow: Record<string, number> = {}): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const body = (await response.text()).replace(/switch\s*\(command\)\s*\{/, `
      if (command === 'architect_set_council') (window.__councilCalls ??= []).push(structuredClone(args.council));
      if (command === 'architect_start') (window.__councilStarts ??= []).push(args.text);
      if (command === 'architect_council_accept') (window.__councilAccepts ??= []).push(args.sessionId);
      if (command === 'architect_set_council' && ${delay} && (!${JSON.stringify(delaySession)} || args.sessionId === ${JSON.stringify(delaySession)})) await new Promise(done => setTimeout(done, ${delay}));
      if (${JSON.stringify(slow)}[command]) await new Promise(done => setTimeout(done, ${JSON.stringify(slow)}[command]));
      if (window.__hold?.[command]) await window.__hold[command];
      if (${JSON.stringify(refuse)}[command]) throw new Error(${JSON.stringify(refuse)}[command]);
      switch (command) {
    `);
    await route.fulfill({ response, body });
  });
  await page.goto(url);
  await expect(page.getByRole('textbox', { name: 'Message your coding agent' })).toBeVisible({ timeout: 30_000 });
  // The thread's composer is drawn at once, then again when its first page of messages arrives (renderTranscript then
  // renderComposer, in one task). A click spanning that redraw presses the old Council button and releases on the new one,
  // so no click reaches either; the transcript's messages mean the second draw is done.
  await expect(page.locator('#transcript .message').first()).toBeVisible({ timeout: 30_000 });
}
export const calls = (page: Page) => page.evaluate(() => (window as any).__councilCalls ?? []);
export const strip = (page: Page) => page.locator('#composer .council-strip');
export const disclosure = (page: Page) => strip(page).locator('.council-strip-toggle');
const ready = (page: Page) => expect(page.locator('html')).toHaveAttribute('data-ready', '');
/** Past the quiet window after a thread first shows (motion plays only for changes after it). */
export const settle = async (page: Page) => { await ready(page); await expect(button(page)).toBeVisible(); await page.waitForTimeout(700); };

/** A new thread draws its composer twice (at once, then when its page loads); a draft typed in between is lost. Waits
 *  until the prompt stays the same element across two polls. */
export const composerSettled = (page: Page) => page.waitForFunction(() => {
  const seen = window as any, now = document.querySelector('#prompt'), same = Boolean(now) && seen.__prompt === now;
  seen.__prompt = now; return same;
}, undefined, { polling: 300 });
