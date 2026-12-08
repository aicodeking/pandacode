import { expect, test } from '@playwright/test';
import { calls as voiceCalls, pill as voicePill, release as releaseVoice, start as startVoice } from '../voice-test-helpers';
import { type BootWindow, heldNewTask, startHeldDraft } from './helpers';

test('dismissing voice-compact mode invalidates promptMetricsCache and restores normal prompt sizing', async ({ page }) => {
  test.setTimeout(30_000);
  await page.goto('/');
  const prompt = page.locator('#prompt');
  const height = () => prompt.evaluate(el => parseFloat((el as HTMLTextAreaElement).style.height));
  // The wake-ups strip redraws the composer on startup and clears any simulated compact state.
  await expect(page.locator('#composer #wake-strip')).toBeVisible({ timeout: 15_000 });
  await prompt.fill('Hello');
  const normalHeight = await height();
  expect(normalHeight).toBeGreaterThanOrEqual(70);

  // Enter voice-compact mode and trigger a keystroke so promptMetricsCache records compact metrics.
  await page.evaluate(() => {
    const composer = document.querySelector<HTMLElement>('#composer')!;
    const area = document.querySelector<HTMLElement>('#composer-area')!;
    composer.style.setProperty('--voice-prompt-height', '40px');
    composer.setAttribute('data-voice-compact', '');
    area.setAttribute('data-voice-compact', '');
  });
  await prompt.focus();
  await page.keyboard.press('Backspace');
  await expect.poll(height).toBeLessThanOrEqual(40);

  // Clear voice-compact mode (as VoicePillPlacement.clearCompactDraft does) and type a character.
  await page.evaluate(() => {
    const composer = document.querySelector<HTMLElement>('#composer')!;
    const area = document.querySelector<HTMLElement>('#composer-area')!;
    area.removeAttribute('data-voice-compact');
    composer.removeAttribute('data-voice-compact');
    composer.style.removeProperty('--voice-prompt-height');
  });
  await page.keyboard.type('o');
  await expect.poll(height).toBe(normalHeight);
});

for (const phase of ['recording', 'transcribing']) {
  test(`Cmd+N hydration keeps voice input that is ${phase}`, async ({ page }) => {
    await heldNewTask(page, '/?voice=delayed');
    await startHeldDraft(page);
    await startVoice(page);
    const stops = async () => (await voiceCalls(page)).filter((entry: { command: string }) => entry.command === 'voice_stop');
    if (phase === 'transcribing') {
      await page.keyboard.press('Enter');
      await expect(voicePill(page)).toHaveAttribute('data-phase', phase);
    }
    await page.evaluate(() => (window as BootWindow).__releaseDraft!());
    const field = page.locator('#prompt');
    await expect(field).not.toHaveAttribute('data-session-id', /^pending-draft:/);
    await expect(voicePill(page)).toHaveAttribute('data-phase', phase);
    await expect(page.getByRole('button', { name: 'Dictation pending in another thread', exact: true })).toHaveCount(0);
    expect(await stops()).toHaveLength(phase === 'recording' ? 0 : 1);
    if (phase === 'recording') await page.keyboard.press('Enter');
    await releaseVoice(page);
    await expect(field).toHaveValue('A dictated draft.');
    expect(await stops()).toHaveLength(1);
  });
}

test('failed Cmd+N creation releases voice input so another thread can record', async ({ page }) => {
  await heldNewTask(page, '/?voice=delayed');
  await startHeldDraft(page);
  await startVoice(page);
  await page.evaluate(() => (window as BootWindow).__releaseDraft!('Could not create task'));
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
  await startVoice(page);
  expect((await voiceCalls(page)).filter((entry: { command: string }) => entry.command === 'voice_cancel')).toHaveLength(1);
});
