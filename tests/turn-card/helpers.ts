import { expect, type Page } from '@playwright/test';

// One card per agent turn (src/turn-card.ts): header (sentence + elapsed time) over the trace,
// the reply's inner card (clamped, Read more), and a footer that opens the turn's diff.
export const transcript = (page: Page) => page.getByRole('log', { name: 'Conversation', exact: true });
export const cards = (page: Page) => transcript(page).locator('.turn-card:not(.is-live)');

export async function open(page: Page): Promise<string[]> {
  const errors: string[] = [];
  page.on('pageerror', error => errors.push(error.message));
  await page.goto('/?cards');
  await page.locator('.task-item', { hasText: 'Turn cards' }).click();
  await expect(page.locator('.task-item.selected .task-title')).toHaveText('Turn cards');
  await expect(cards(page)).toHaveCount(2);
  return errors;
}

export const liveEvent = (page: Page, event: Record<string, unknown>) => page.evaluate(async event => {
  const sessionId = document.querySelector<HTMLElement>('.task-item.selected')!.dataset.id;
  (window as any).__previewEmit('agent-event', { sessionId, text: '', ...event });
}, event);

export const step = (id: string, status: string, output = '') => ({ kind: 'tool', tool: { id, name: 'Bash', status, input: `run ${id}`, output } });
