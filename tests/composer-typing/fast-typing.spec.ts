import { expect, test } from '@playwright/test';
import { openComposer } from './helpers';

/* Fast typing never loses or reorders a character while a reply streams, the run ends and the composer redraws
 * around the prompt (its draft is saved and restored by renderComposer) in the middle of the typing. */
test('typing fast while a reply is streaming keeps every character through the run end and composer redraw', async ({ page }) => {
  const field = await openComposer(page);
  const sessionId = await field.getAttribute('data-session-id');
  const emit = (event: Record<string, unknown>) => page.evaluate(payload => {
    (window as Window & { __previewEmit: (name: string, event: unknown) => void }).__previewEmit('agent-event', payload);
  }, { sessionId, ...event });
  const text = 'the quick brown fox jumps over the lazy dog, '.repeat(6);
  expect(text.length).toBeGreaterThan(200);

  await emit({ kind: 'text', text: 'Streaming the reply.' });
  await expect(page.locator('#stream-region .live-text')).toContainText('Streaming the reply.');
  const running = page.locator('#composer.composer-running');
  await expect(running).toHaveCount(1);
  // Not awaited: the stream events and the run end land between keystrokes.
  const typing = page.keyboard.type(text, { delay: 0 });
  for (let chunk = 0; chunk < 8; chunk++) await emit({ kind: 'text', text: `\n\nParagraph ${chunk} of the streamed reply.` });
  await emit({ kind: 'status', text: 'Working' });
  await emit({ kind: 'done' });
  await typing;
  await expect(running).toHaveCount(0);
  await expect(field).toHaveValue(text);
  await expect(field).toBeFocused();
});
