import { expect, type Page } from '@playwright/test';
import { accountSwitch, announceMirror, exposePreviewMessages, pairs, say, scrollTopUntil, setThread } from '../transcript-fixtures';

/* A long thread draws only its newest turns (src/transcript-rows.ts). The mirror thread's page holds messages
 * 300–399 as 50 two-message turns, so the 20-message window (OPEN_BUDGET) opens at message 380. */

export const OLDEST_DRAWN = 380, OLDEST_LOADED = 300;

export const transcriptOf = (page: Page) => page.locator('#transcript');

export const message = (page: Page, n: number) => transcriptOf(page).getByText(`Message ${String(n).padStart(3, '0')}`, { exact: true });

/** Fails the test on anything thrown, in a handler or a promise. */
export function watchErrors(page: Page): string[] {
  const errors: string[] = [];
  page.on('pageerror', error => errors.push(error.message));
  return errors;
}

export async function seed(page: Page): Promise<void> {
  await page.goto('/');
  await page.locator('#navigation .task-item').first().waitFor();
  await page.evaluate(() => (window as any).__previewMirrorThread(400, 400));
}

export const row = (page: Page) => page.locator('#navigation .task-item').filter({ hasText: 'Long remote thread' });

export async function openLong(page: Page): Promise<void> {
  await seed(page);
  await row(page).click();
  await expect(message(page, 399)).toBeVisible();
  await expect(message(page, OLDEST_DRAWN)).toHaveCount(1);
  await expect(message(page, OLDEST_DRAWN - 1)).toHaveCount(0);
}

/** The mirror thread holding `list` instead, opened. */
export async function openThread(page: Page, list: Parameters<typeof setThread>[2]): Promise<void> {
  await exposePreviewMessages(page);
  await seed(page);
  await setThread(page, 'mirror-long', list);
  await row(page).click();
}

export const scrollUntilDrawn = (page: Page, n: number): Promise<void> => scrollTopUntil(page, '#transcript', `Message ${String(n).padStart(3, '0')}`);

export const drawnNumbers = (page: Page) => transcriptOf(page).evaluate(node => [...new Set((node.textContent ?? '').match(/Message \d{3}/g) ?? [])].map(text => Number(text.slice(8))));

/** The oldest drawn message once it has held still for `quietMs`: a step lands a slice per frame, and once its slices
 *  are in the window may still widen by design (the prefetched page joining and stepping), so one read can fall between. */
export async function stableOldest(page: Page, quietMs = 500): Promise<number> {
  const handle = await page.waitForFunction(quiet => {
    const node = document.querySelector('#transcript'), match = (node?.textContent ?? '').match(/Message (\d{3})/);
    const oldest = match ? Number(match[1]) : -1, w = window as unknown as { __oldestSeen?: { value: number; since: number } };
    const now = performance.now(), seen = w.__oldestSeen;
    if (!seen || seen.value !== oldest) { w.__oldestSeen = { value: oldest, since: now }; return false; }
    // Wrapped: an oldest of 0 (the whole thread drawn) is falsy and would never end the wait.
    return now - seen.since >= quiet ? { oldest } : false;
  }, quietMs, { polling: 100, timeout: 10_000 });
  await page.evaluate(() => { delete (window as unknown as { __oldestSeen?: unknown }).__oldestSeen; });
  return ((await handle.jsonValue()) as { oldest: number }).oldest;
}

// A last turn with an account note, then a message joining it: the row redraws and the note's old node goes back in.
export const noted = () => [...pairs(46), accountSwitch(92, 'Moved to the backup account')];

export async function joinLastTurn(page: Page, n: number): Promise<void> {
  await page.evaluate(extra => (window as any).__previewMessages['mirror-long'].push(extra), say(n, 'assistant', `Message 0${n}`));
  await announceMirror(page, 'mirror-long');
  await expect(message(page, n)).toHaveCount(1);
  await expect(transcriptOf(page).locator('details.account-switch-note')).toHaveCount(1);
}

export function oversizedHistory(older: number, kib: number, first: string, last = 'Latest reply') {
  // Find reads closed details, whose padding does not need to lay out when the reply draws.
  const padding = 'x'.repeat(kib * 1024);
  return Array.from({ length: 50 }, (_, turn) => [
    say(turn * 2, 'user', `Question ${turn}`),
    say(turn * 2 + 1, 'assistant', turn < older
      ? `${turn === 0 ? first : `Oversized history ${turn}`}\n\n<details><summary>Padding</summary>\n\n${padding}\n\n</details>`
      : turn === 49 ? last : `Reply ${turn}`),
  ]).flat();
}

export const text = (page: Page, value: string) => transcriptOf(page).getByText(value, { exact: true });

export const CARD_LIMIT = 10;

/** Records the card count after every change to the transcript's rows, from before the thread opens. */
export const sampleCards = (page: Page) => page.evaluate(() => {
  const w = window as any, host = document.querySelector('#transcript')!;
  w.__cardCounts = [];
  w.__cardSampler?.disconnect();
  w.__cardSampler = new MutationObserver(() => w.__cardCounts.push(host.querySelectorAll('.turn-card').length));
  w.__cardSampler.observe(host, { childList: true });
});

export const cardSamples = (page: Page) => page.evaluate(() => (window as any).__cardCounts as number[]);

/* A local thread opens with one read (open_thread): its page, task and team land together, so a held task or team holds
 * the rows too. Until it lands the thread shows its loading line and sending stays off; then everything draws at once. */
export const loading = (page: Page) => transcriptOf(page).locator('.history-loading');
