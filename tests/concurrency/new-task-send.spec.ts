import { expect, test, type Page } from '@playwright/test';

async function gate(page: Page, command: 'list_providers' | 'send_message') {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const body = (await response.text()).replace(/switch\s*\(command\)\s*\{/, `
      if (command === 'send_message') window.sends.push([args.sessionId, args.text]);
      if (command === '${command}') {
        const result = await gate;
        if (command === 'send_message') throw new Error('rejected for test');
        if (result !== undefined) return result;
      }
      switch (command) {`);
    await route.fulfill({ response, body: `window.sends = []; const gate = new Promise(done => window.releaseGate = done);\n${body}` });
  });
  await page.goto('/');
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-1');
}

for (const outcome of ['created', 'navigated', 'no providers']) test(`Enter before the New task placeholder: ${outcome}`, async ({ page }) => {
  await gate(page, 'list_providers');
  const create = page.locator('.new-task-button'), prompt = page.locator('#prompt');
  await create.click();
  await expect(create).toHaveAttribute('aria-busy', 'true');
  await expect(prompt).toHaveAttribute('data-session-id', 'session-1');
  await prompt.fill('only the new task');
  await prompt.press('Enter');
  if (outcome === 'navigated') {
    await page.locator('.task-item[data-id="session-2"]').click();
    await expect(prompt).toHaveAttribute('data-session-id', 'session-2');
  }
  await page.evaluate(fail => (window as any).releaseGate(fail ? [] : undefined), outcome === 'no providers');
  await expect(create).not.toHaveAttribute('aria-busy', 'true');
  if (outcome === 'created') {
    const id = await prompt.getAttribute('data-session-id');
    expect(id).not.toBe('session-1');
    await expect.poll(() => page.evaluate(() => (window as any).sends)).toEqual([[id, 'only the new task']]);
  } else expect(await page.evaluate(() => (window as any).sends)).toEqual([]);
  if (outcome !== 'no providers') await page.locator('.task-item[data-id="session-1"]').click();
  await expect(prompt).toHaveValue(outcome === 'created' ? '' : 'only the new task');
});

for (const newer of ['', 'newer text']) test(`rejected /plan restores exactly the command before "${newer}"`, async ({ page }) => {
  await gate(page, 'send_message');
  await page.locator('.task-item[data-id="session-2"]').click();
  await expect(page.locator('#prompt')).toHaveAttribute('data-session-id', 'session-2');
  const prompt = page.locator('#prompt');
  await prompt.fill('/plan map');
  await prompt.press('Enter');
  await expect.poll(() => page.evaluate(() => (window as any).sends)).toEqual([['session-2', 'map']]);
  if (newer) await prompt.fill(newer);
  await page.evaluate(() => (window as any).releaseGate());
  await expect(prompt).toHaveValue(['/plan map', newer].filter(Boolean).join('\n'));
});
