import { expect, test, type Page } from '@playwright/test';

async function gate(page: Page, command: 'list_providers' | 'send_message' | 'read_file', draft = false) {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const body = (await response.text()).replace(/switch\s*\(command\)\s*\{/, `
      if (${draft} && command === 'get_task' && args.sessionId === 'session-1') return { ...session(args.sessionId), draft: true };
      if (command === 'send_message') window.sends.push([args.sessionId, args.text]);
      if (command === 'import_prompt_image' && window.holdImage) await new Promise(done => window.releaseImage = done);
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

for (const image of ['attached', 'pending']) test(`New task keeps the draft with an image pasted after Enter: ${image}`, async ({ page }) => {
  await gate(page, 'list_providers');
  const create = page.locator('.new-task-button'), prompt = page.locator('#prompt');
  const chip = page.locator('#attachments .prompt-chip-image');
  const draft = '/plan review this screenshot';
  await create.click();
  await expect(create).toHaveAttribute('aria-busy', 'true');
  await prompt.fill(draft);
  await prompt.press('Enter');
  await prompt.evaluate((el, hold) => {
    (window as any).holdImage = hold;
    const data = new DataTransfer();
    const bytes = Uint8Array.from(atob('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg=='), char => char.charCodeAt(0));
    data.items.add(new File([bytes], 'shot.png', { type: 'image/png' }));
    el.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
  }, image === 'pending');
  if (image === 'pending') await page.waitForFunction(() => typeof (window as any).releaseImage === 'function');
  else await expect(chip).toBeVisible();
  await prompt.press('Enter');
  await page.evaluate(() => (window as any).releaseGate());
  await expect(create).not.toHaveAttribute('aria-busy', 'true');
  await expect(prompt).not.toHaveAttribute('data-session-id', 'session-1');
  if (image === 'pending') await page.evaluate(() => (window as any).releaseImage());
  await page.locator('.task-item[data-id="session-1"]').click();
  await expect(prompt).toHaveAttribute('data-session-id', 'session-1');
  await expect(chip).toBeVisible();
  expect(await page.evaluate(() => (window as any).sends)).toEqual([]);
  await expect(prompt).toHaveValue(draft);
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

for (const draft of [false, true]) test(`New task keeps a project file attached after Enter in the original ${draft ? 'draft' : 'thread'}`, async ({ page }) => {
  await gate(page, 'list_providers', draft);
  const create = page.locator('.new-task-button'), prompt = page.locator('#prompt');
  const file = page.locator('#attachments [data-path="README.md"]');
  await page.getByRole('button', { name: 'Toggle file explorer', exact: true }).click();
  await create.click();
  await expect(create).toHaveAttribute('aria-busy', 'true');
  await prompt.fill('review this file');
  await prompt.press('Enter');
  await page.locator('.file-row[data-id="file:README.md"]').hover();
  await page.getByRole('button', { name: 'Attach README.md', exact: true }).click();
  await expect(file).toBeVisible();
  await page.evaluate(() => (window as any).releaseGate());
  await expect(create).not.toHaveAttribute('aria-busy', 'true');
  await expect(prompt).not.toHaveAttribute('data-session-id', 'session-1');
  if (draft) await create.click();
  else await page.locator('.task-item[data-id="session-1"]').click();
  await expect(prompt).toHaveAttribute('data-session-id', 'session-1');
  expect(await page.evaluate(() => (window as any).sends)).toEqual([]);
  await expect(prompt).toHaveValue('review this file');
  await expect(file).toBeVisible();
});

test('a project file sent while another thread opens does not come back', async ({ page }) => {
  await gate(page, 'read_file');
  const prompt = page.locator('#prompt'), file = page.locator('#attachments [data-path="README.md"]');
  await page.getByRole('button', { name: 'Toggle file explorer', exact: true }).click();
  await page.locator('.file-row[data-id="file:README.md"]').hover();
  await page.getByRole('button', { name: 'Attach README.md', exact: true }).click();
  await expect(file).toBeVisible();
  await prompt.fill('review this file');
  await prompt.press('Enter');
  await page.locator('.task-item[data-id="session-2"]').click();
  await expect(prompt).toHaveAttribute('data-session-id', 'session-2');
  expect(await page.evaluate(() => (window as any).sends)).toEqual([]);
  await page.evaluate(() => (window as any).releaseGate());
  await expect.poll(() => page.evaluate(() => (window as any).sends.length)).toBe(1);
  await page.locator('.task-item[data-id="session-1"]').click();
  await expect(prompt).toHaveAttribute('data-session-id', 'session-1');
  await expect(prompt).toHaveValue('');
  await expect(file).toHaveCount(0);
});
