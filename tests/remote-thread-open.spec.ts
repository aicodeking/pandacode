import { expect, test } from '@playwright/test';

/* A long thread on another computer opens on its newest page (remote/mirror.rs copies the
 * host's tail first); older pages copied behind it prepend without moving the reader. */

test('a long mirror thread shows its newest messages first and older ones prepend in place', async ({ page }) => {
  // Records which older pages the thread asks for: a page can land loaded but not yet drawn (transcript-rows draws older
  // turns only as the reader nears the top), so what was read is checked here and what is drawn on screen.
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const body = source.replace(/switch\s*\(command\)\s*\{/, `if (command === 'get_messages' && args.sessionId === 'mirror-long' && args.beforeId != null) (window.__olderReads ??= []).push(args.beforeId);
      switch (command) {`);
    await route.fulfill({ response, body });
  });
  const olderReads = () => page.evaluate(() => (window as any).__olderReads ?? []);
  await page.goto('/');
  await page.locator('#navigation .task-item').first().waitFor();
  await page.evaluate(() => (window as any).__previewMirrorThread(400, 30));
  await page.locator('#navigation .task-item').filter({ hasText: 'Long remote thread' }).click();
  const transcript = page.locator('#transcript');
  const message = (n: number) => transcript.getByText(`Message ${String(n).padStart(3, '0')}`, { exact: true });
  await expect(message(399)).toBeVisible();
  // The opening page is the host's whole 30-message tail (within the 50-message open page). The transcript draws only
  // its newest turns at first (transcript-rows OPEN_BUDGET), so the oldest of them joins as the reader scrolls up.
  await expect(async () => {
    const drawn = await message(370).count();
    if (!drawn) await transcript.evaluate(node => { node.scrollTop = 0; node.dispatchEvent(new Event('scroll')); });
    expect(drawn).toBe(1);
  }).toPass({ intervals: [50] });
  await expect(message(369)).toHaveCount(0);
  await transcript.evaluate(node => { node.scrollTop = node.scrollHeight; node.dispatchEvent(new Event('scroll')); });
  // The reader scrolled up a little; an older page arriving must not move what they read.
  await page.waitForTimeout(300);
  await transcript.evaluate(node => { node.scrollTop -= 300; node.dispatchEvent(new WheelEvent('wheel', { deltaY: -300 })); });
  const reading = async () => (await message(385).boundingBox())!.y;
  const before = await reading();

  expect(await olderReads()).toEqual([]);

  // The copied backfill brings one older page (messages 270–369) behind the reader.
  await page.evaluate(() => (window as any).__previewMirrorBackfill(200));
  await expect.poll(olderReads).toEqual([100370]);
  await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => setTimeout(resolve, 100)))));
  await expect(message(269)).toHaveCount(0);
  expect(Math.abs((await reading()) - before)).toBeLessThanOrEqual(1);

  // The rest waits for the reader: scrolling up loads it as in any thread.
  await page.evaluate(() => (window as any).__previewMirrorBackfill(200));
  await page.waitForTimeout(300);
  expect(await olderReads()).toEqual([100370]);
  await expect(message(269)).toHaveCount(0);
  for (let i = 0; i < 20 && !(await message(170).count()); i++) {
    await transcript.evaluate(node => { node.scrollTop = 0; node.dispatchEvent(new Event('scroll')); });
    await page.waitForTimeout(100);
  }
  await expect(message(270)).toHaveCount(1);
  await expect(message(170)).toHaveCount(1);
});

test('a task on another computer shows a remote-toned icon named for that computer', async ({ page }) => {
  await page.goto('/');
  await page.locator('#navigation .task-item').first().waitFor();
  await page.evaluate(() => (window as any).__previewMirrorThread(10, 10));
  const row = page.locator('#navigation .task-item').filter({ hasText: 'Long remote thread' });
  const mark = row.getByRole('img', { name: 'Runs on Studio iMac', exact: true });
  await expect(mark).toBeVisible();
  await expect(mark).toHaveAttribute('title', 'Runs on Studio iMac');
  const toned = await mark.evaluate(el => { const probe = document.createElement('i'); probe.style.color = 'var(--ds-tone-remote)'; document.body.append(probe); const tone = getComputedStyle(probe).color; probe.remove(); return getComputedStyle(el).color === tone; });
  expect(toned).toBe(true);
});
