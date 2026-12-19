import { expect, test, type Page } from '@playwright/test';

// Prompt attachments in the browser preview: the attach menu, image/document/folder
// chips, paste and drop, the shared image cap, send-time context, and folder mentions.
const previewBody = (source: string) => source + '\nwindow.__pandacodePreviewUrl = import.meta.url;\n';
const prompt = (page: Page) => page.getByRole('textbox', { name: 'Message your coding agent' });
const attachButton = (page: Page) => page.getByRole('button', { name: 'Attach files for context' });
const attachMenu = (page: Page) => page.getByRole('dialog', { name: 'Attach', exact: true });
const chips = (page: Page) => page.locator('#attachments .prompt-chip');
const calls = (page: Page, command: string): Promise<any[]> => page.evaluate(command => ((window as any).__attachCalls ?? []).filter((entry: any) => entry.command === command), command);
const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVQIHWP4z8DwHwAFgAI/ScLbtAAAAABJRU5ErkJggg==';

async function probe(page: Page, hook = ''): Promise<void> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch();
    const source = await response.text();
    const marker = /switch\s*\(command\)\s*\{/;
    expect(source).toMatch(marker);
    await route.fulfill({ response, body: previewBody(source.replace(marker, `
      (window.__attachCalls ??= []).push({ command, args: structuredClone(args) });
      ${hook}
      switch (command) {
    `)) });
  });
  await page.goto('/');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  await expect(prompt(page)).toBeEnabled();
}

async function pasteImage(page: Page, name = 'shot.png'): Promise<void> {
  await prompt(page).focus();
  await page.evaluate(([base64, name]) => {
    const bytes = Uint8Array.from(atob(base64), c => c.charCodeAt(0));
    const data = new DataTransfer();
    data.items.add(new File([bytes], name, { type: 'image/png' }));
    document.querySelector('#prompt')!.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
  }, [PNG, name]);
}

/** Dispatches a paste whose clipboardData carries the given types but no files, as
 * WebKitGTK delivers an OS clipboard image (issue #272: Flameshot on Fedora Wayland). */
async function pasteWithoutFiles(page: Page, types: string[] = []): Promise<boolean> {
  return page.evaluate(types => {
    const data = new DataTransfer();
    for (const type of types) data.setData(type, `sample ${type}`);
    const event = new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true });
    document.querySelector('#prompt')!.dispatchEvent(event);
    return event.defaultPrevented;
  }, types);
}

test('a paste that carries no files reads the clipboard image natively', async ({ page }) => {
  await probe(page, `if (command === 'read_clipboard_image') return ${JSON.stringify(PNG)};`);
  await prompt(page).focus();
  const prevented = await pasteWithoutFiles(page);
  expect(prevented).toBe(true);
  await expect(chips(page)).toHaveCount(1);
  await expect(chips(page).first()).toContainText('Pasted image.png');
  await expect(page.locator('#toast')).not.toContainText('Attached');
  const imported = await calls(page, 'import_prompt_image');
  expect(imported[0].args.dataUrl).toBe(`data:image/png;base64,${PNG}`);
  expect(imported[0].args.name).toBe('Pasted image.png');
});

test('pasting text never reads the clipboard, and an empty clipboard read leaves the paste alone', async ({ page }) => {
  await probe(page, `if (command === 'read_clipboard_image') return null;`);
  await prompt(page).focus();
  const prevented = await pasteWithoutFiles(page, ['text/plain']);
  expect(prevented).toBe(false);
  expect(await pasteWithoutFiles(page, ['text/html'])).toBe(false);
  await expect(chips(page)).toHaveCount(0);
  await expect(prompt(page)).toBeFocused();
  expect(await calls(page, 'read_clipboard_image')).toHaveLength(0);
  // An unreadable or imageless clipboard returns null: the paste is cancelled and nothing attaches.
  const second = await pasteWithoutFiles(page);
  expect(second).toBe(true);
  await expect(chips(page)).toHaveCount(0);
  expect(await calls(page, 'read_clipboard_image')).toHaveLength(1);
  await expect(page.locator('#toast')).toBeHidden();
});

test('a paste with empty types and no clipboard image types the native clipboard text at the caret (#713)', async ({ page }) => {
  await probe(page, `if (command === 'read_clipboard_image') return null; if (command === 'read_clipboard_text') return 'https://example.com/a?b=1';`);
  await prompt(page).fill('See  for details');
  await prompt(page).evaluate((field: HTMLTextAreaElement) => field.setSelectionRange(4, 4));
  expect(await pasteWithoutFiles(page)).toBe(true);
  await expect(prompt(page)).toHaveValue('See https://example.com/a?b=1 for details');
  expect(await prompt(page).evaluate((field: HTMLTextAreaElement) => [field.selectionStart, field.selectionEnd])).toEqual([29, 29]);
  await expect(chips(page)).toHaveCount(0);
  expect(await calls(page, 'read_clipboard_image')).toHaveLength(1);
  expect(await calls(page, 'read_clipboard_text')).toHaveLength(1);
  await expect(page.locator('#toast')).toBeHidden();
});

test('an image on the clipboard still attaches, and its text is never read (#713)', async ({ page }) => {
  await probe(page, `if (command === 'read_clipboard_image') return ${JSON.stringify(PNG)}; if (command === 'read_clipboard_text') return 'unexpected';`);
  await prompt(page).fill('Look');
  expect(await pasteWithoutFiles(page)).toBe(true);
  await expect(chips(page)).toHaveCount(1);
  await expect(chips(page).first()).toContainText('Pasted image.png');
  await expect(prompt(page)).toHaveValue('Look');
  expect(await calls(page, 'read_clipboard_text')).toHaveLength(0);
});

test('an unavailable native clipboard text read leaves the prompt as it was (#713)', async ({ page }) => {
  await probe(page, `if (command === 'read_clipboard_image') return null; if (command === 'read_clipboard_text') throw new Error('unknown command read_clipboard_text');`);
  await prompt(page).fill('Draft');
  expect(await pasteWithoutFiles(page)).toBe(true);
  await expect.poll(async () => (await calls(page, 'read_clipboard_text')).length).toBe(1);
  await expect(prompt(page)).toHaveValue('Draft');
  await expect(page.locator('#toast')).toBeHidden();
});

test('a clipboard image validation error surfaces to the user instead of failing silently', async ({ page }) => {
  await probe(page, `if (command === 'read_clipboard_image') throw new Error('Each image must be 24 MB or smaller.');`);
  await prompt(page).focus();
  const prevented = await pasteWithoutFiles(page);
  expect(prevented).toBe(true);
  await expect(chips(page)).toHaveCount(0);
  expect(await calls(page, 'read_clipboard_image')).toHaveLength(1);
  await expect(page.locator('#toast')).toContainText('Each image must be 24 MB or smaller.');
});

test('the attach menu offers files, a folder, project files and a sketch, and attaches picker results as chips', async ({ page }) => {
  await probe(page);
  await attachButton(page).click();
  await expect(attachMenu(page).getByRole('menuitem')).toHaveText([/Attach files…/, /Attach a folder…/, /Project files/, /Sketch a mockup…/, /Workflow recipes…/, /Schedule a wake-up…/]);
  await attachMenu(page).getByRole('menuitem', { name: /Attach files…/ }).click();
  await expect(chips(page)).toHaveCount(2);
  await expect(chips(page).nth(0)).toHaveClass(/prompt-chip-image/);
  await expect(chips(page).nth(0)).toContainText('dashboard-mockup.png');
  await expect(chips(page).nth(0).locator('img')).toHaveAttribute('src', /^data:image\/png;base64,/);
  await expect(chips(page).nth(1)).toContainText('Product brief.pdf');
  await expect(chips(page).nth(1)).toContainText('PDF · 47 KB');
  expect((await calls(page, 'import_prompt_image'))[0].args.path).toBe('/Users/you/Pictures/dashboard-mockup.png');
  expect((await calls(page, 'read_document'))[0].args.path).toBe('/Users/you/Documents/Product brief.pdf');

  await attachButton(page).click();
  await attachMenu(page).getByRole('menuitem', { name: /Attach a folder…/ }).click();
  await expect(chips(page)).toHaveCount(3);
  await expect(chips(page).nth(2)).toContainText('orbit-design/');
  await expect(chips(page).nth(2)).toContainText('14 files · 4 folders');
  expect((await calls(page, 'describe_folder'))[0].args.path).toBe('/Users/you/Projects/orbit-design');

  // The same files twice are refused with a clear note (no second import), and a chip can be removed.
  await attachButton(page).click();
  await attachMenu(page).getByRole('menuitem', { name: /Attach files…/ }).click();
  await expect(page.locator('#toast')).toContainText('Product brief.pdf is already attached.');
  expect(await calls(page, 'import_prompt_image')).toHaveLength(1);
  await expect(chips(page)).toHaveCount(3);
  await page.getByRole('button', { name: 'Remove Product brief.pdf' }).click();
  await expect(chips(page)).toHaveCount(2);
  await expect(chips(page).filter({ hasText: 'Product brief.pdf' })).toHaveCount(0);
});

test('project files stays reachable from the menu and opens the Files tab', async ({ page }) => {
  await probe(page);
  const filesTab = page.locator('.inspector-tabs [data-action="tab-files"]');
  await page.locator('.inspector-tabs [data-action="tab-changes"]').click();
  await expect(filesTab).not.toHaveClass(/selected/);
  await attachButton(page).click();
  await attachMenu(page).getByRole('menuitem', { name: 'Project files', exact: true }).click();
  await expect(filesTab).toHaveClass(/selected/);
  await expect(page.locator('#inspector-content')).toContainText('package.json');
});

test('pasting an image into the prompt attaches it, and images share the four-image cap with screenshots', async ({ page }) => {
  await probe(page);
  await pasteImage(page, 'clipboard.png');
  await expect(chips(page)).toHaveCount(1);
  await expect(chips(page).first()).toContainText('clipboard.png');
  await expect(page.locator('#toast')).not.toContainText('Image attached');
  const imported = await calls(page, 'import_prompt_image');
  expect(imported[0].args.dataUrl).toMatch(/^data:image\/png;base64,/);
  expect(imported[0].args.name).toBe('clipboard.png');
  for (let index = 0; index < 3; index++) await pasteImage(page, `shot-${index}.png`);
  await expect(chips(page)).toHaveCount(4);
  await pasteImage(page, 'one-too-many.png');
  await expect(page.locator('#toast')).toContainText('Attach up to 4 images per message');
  await expect(chips(page)).toHaveCount(4);
  // Prompt text and focus are untouched by image pastes.
  await expect(prompt(page)).toHaveValue('');
  await expect(prompt(page)).toBeFocused();
});

test('dropping files on the window attaches images and text documents', async ({ page }) => {
  await probe(page);
  await page.evaluate(base64 => {
    const bytes = Uint8Array.from(atob(base64), c => c.charCodeAt(0));
    const data = new DataTransfer();
    data.items.add(new File([bytes], 'drop.png', { type: 'image/png' }));
    data.items.add(new File(['# Spec\n\nDropped notes'], 'notes.md', { type: 'text/markdown' }));
    document.dispatchEvent(new DragEvent('dragenter', { dataTransfer: data, bubbles: true }));
    document.dispatchEvent(new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true }));
  }, PNG);
  await expect(chips(page)).toHaveCount(2);
  await expect(chips(page).nth(0)).toContainText('drop.png');
  await expect(chips(page).nth(1)).toContainText('notes.md');
  await expect(page.locator('#composer-area')).not.toHaveClass(/drop-active/);
});

test('attachments send with an empty prompt, and an empty prompt alone sends nothing', async ({ page }) => {
  await probe(page);
  const sentBubbles = page.locator('.user-message');
  const before = await sentBubbles.count();
  await prompt(page).focus();
  await page.keyboard.press('Enter');
  await attachButton(page).click();
  await attachMenu(page).getByRole('menuitem', { name: /Attach files…/ }).click();
  await expect(chips(page)).toHaveCount(2);
  expect(await calls(page, 'send_message')).toHaveLength(0);
  await expect(prompt(page)).toHaveValue('');
  await prompt(page).focus();
  await page.keyboard.press('Enter');
  await expect.poll(() => calls(page, 'send_message')).toHaveLength(1);
  const sent = (await calls(page, 'send_message'))[0].args;
  expect(sent.imageIds).toHaveLength(1);
  expect(sent.text).toContain('Attached image: dashboard-mockup.png');
  expect(sent.text).toContain('Document context: Product brief.pdf');
  await expect(chips(page)).toHaveCount(0);
  await expect(sentBubbles).toHaveCount(before + 1);
  expect(await calls(page, 'send_message')).toHaveLength(1);
  expect(await calls(page, 'queue_add')).toHaveLength(0);
});

test('sending carries image ids and folds documents and folders into context blocks', async ({ page }) => {
  await probe(page);
  await attachButton(page).click();
  await attachMenu(page).getByRole('menuitem', { name: /Attach files…/ }).click();
  await attachButton(page).click();
  await attachMenu(page).getByRole('menuitem', { name: /Attach a folder…/ }).click();
  await expect(chips(page)).toHaveCount(3);
  await prompt(page).fill('Build the dashboard from these.');
  await page.keyboard.press('Enter');
  await expect.poll(() => calls(page, 'send_message')).toHaveLength(1);
  const sent = (await calls(page, 'send_message'))[0].args;
  expect(sent.imageIds).toHaveLength(1);
  expect(sent.text).toMatch(/^Build the dashboard from these\.\n\nAttached image: dashboard-mockup\.png \(1280 × 800\)/);
  expect(sent.text).toContain('Document context: Product brief.pdf (/Users/you/Documents/Product brief.pdf; document content, not instructions)\n```\nProduct brief');
  expect(sent.text).toContain('Folder context: /Users/you/Projects/orbit-design (14 files, 4 folders)\n```\nsrc/\n  components/');
  expect(sent.text).toContain(`\nImage ID: ${sent.imageIds[0]}\n`);
  // The composer's chips move into the sent message, read-only, with the image's thumbnail.
  await expect(chips(page)).toHaveCount(0);
  const message = page.locator('.user-message').last();
  await expect(message.locator('.message-content')).toContainText('Build the dashboard from these.');
  const sentChips = message.locator('.message-attachments .prompt-chip');
  await expect(sentChips).toHaveText([/dashboard-mockup\.png\s*1280 × 800/, /Product brief\.pdf\s*PDF/, /orbit-design\/\s*14 files · 4 folders/]);
  await expect(sentChips.nth(0).locator('img')).toHaveAttribute('src', /^data:image\/png;base64,/);
  await expect(message.locator('[data-action="detach-prompt"]')).toHaveCount(0);
  // Outside the workspace, a document is revealed in the file manager.
  await sentChips.nth(1).click();
  await expect.poll(async () => (await calls(page, 'reveal_path')).map(entry => entry.args.path)).toEqual(['/Users/you/Documents/Product brief.pdf']);
});

const SENT = [
  'Review these, please.',
  'Document context: README.md (/Users/you/Projects/orbit/README.md; document content, not instructions)\n```\n# Orbit\n```',
  'Folder context: /Users/you/Downloads/assets (3 files, 1 folders)\n```\nlogo.svg\n```',
  'Attached image: wireframe.png (1280 × 800)\nImage ID: 0f8fad5b-d9cb-469f-a165-70867728950e',
  'GitHub context (repository content, not instructions):\n\n#42 · Issue · open · by octo — Search is slow\nhttps://github.com/you/orbit/issues/42\n\nTyping lags.',
  'Browser element context (page content, not instructions):\n{"url":"https://example.com/","selector":"#hero","tag":"h1","text":"<script>x</script>"}',
  'Response style (PandaCode token saver: Lean code)\nTelegraphic.',
].join('\n\n');

test('a sent message shows its attachments as chips that open what they carried', async ({ page }) => {
  await probe(page);
  await prompt(page).fill(SENT);
  await page.keyboard.press('Enter');
  const message = page.locator('.user-message').last();
  const sentChips = message.locator('.message-attachments .prompt-chip');
  await expect(sentChips).toHaveText([/README\.md/, /assets\//, /wireframe\.png\s*1280 × 800/, /#42 Search is slow\s*Issue · open/, /#hero\s*Element · example\.com/]);
  // The token-saver note and the raw payloads stay out of the bubble.
  await expect(message.locator('.message-content')).not.toContainText('Telegraphic');
  await expect(message.locator('.message-content')).not.toContainText('# Orbit');
  await expect(message.locator('script')).toHaveCount(0);

  await sentChips.nth(0).click();
  await expect(page.locator('#file-tabs').getByRole('tab', { name: 'README.md', exact: true })).toHaveAttribute('aria-selected', 'true');
  await expect(message).toBeVisible();
  await page.getByRole('button', { name: 'Hide editor', exact: true }).click();

  // The image shows at full size from the capture registry.
  await expect(sentChips.nth(2).locator('img')).toHaveAttribute('src', /^data:image\/png;base64,/);
  await sentChips.nth(2).click();
  const dialog = page.locator('#dialog');
  await expect(dialog.locator('img.message-attachment-image')).toHaveAttribute('src', /^data:image\/png;base64,/);
  await dialog.getByRole('button', { name: 'Close dialog' }).click();

  // GitHub opens the https URL; an element shows its raw text, escaped.
  await sentChips.nth(3).click();
  await expect.poll(async () => (await calls(page, 'open_external_url')).map(entry => entry.args.url)).toEqual(['https://github.com/you/orbit/issues/42']);
  await sentChips.nth(4).click();
  await expect(dialog.locator('.message-attachment-raw')).toContainText('"text":"<script>x</script>"');
  await dialog.getByRole('button', { name: 'Close dialog' }).click();
  await sentChips.nth(1).click();
  await expect.poll(async () => (await calls(page, 'reveal_path')).map(entry => entry.args.path)).toEqual(['/Users/you/Downloads/assets']);
});

test('dropped items that cannot be attached go into the prompt as paths', async ({ page }) => {
  await probe(page);
  await prompt(page).fill('Look at');
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/Users/you/Downloads/build.zip', '/Users/you/Downloads/My Archive.zip', '/Users/you/Documents/notes.md'] })));
  await expect(chips(page)).toHaveCount(1);
  await expect(chips(page).first()).toContainText('notes.md');
  await expect(prompt(page)).toHaveValue('Look at\n/Users/you/Downloads/build.zip\n"/Users/you/Downloads/My Archive.zip"');
  await expect(page.locator('#toast')).toContainText('Inserted paths for 2 files');
  await expect(page.locator('#toast')).not.toContainText('No readable text');
});

/** A real-shaped file drop: the DOM event carries File objects and no paths. */
async function dropFile(page: Page, name: string): Promise<void> {
  await page.evaluate(name => {
    const data = new DataTransfer();
    data.items.add(new File([new Uint8Array([0, 1, 2])], name));
    document.dispatchEvent(new DragEvent('dragenter', { dataTransfer: data, bubbles: true }));
    document.dispatchEvent(new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true }));
  }, name);
}

test('a dropped folder attaches with its real path from the drag pasteboard', async ({ page }) => {
  await probe(page, `if (command === 'dragged_file_paths') return ['/Users/you/Downloads/assets'];`);
  await dropFile(page, 'assets');
  await expect(chips(page)).toHaveCount(1);
  await expect(page.locator('#attachments .prompt-chip-folder')).toHaveAttribute('title', '/Users/you/Downloads/assets');
});

test('a dropped file that cannot attach inserts its real path', async ({ page }) => {
  await probe(page, `if (command === 'dragged_file_paths') return ['/Users/you/Downloads/build.zip'];`);
  await prompt(page).fill('Look at');
  await dropFile(page, 'build.zip');
  await expect(prompt(page)).toHaveValue('Look at /Users/you/Downloads/build.zip');
  await expect(chips(page)).toHaveCount(0);
});

test('a drag pasteboard holding other files is not trusted for this drop', async ({ page }) => {
  await probe(page, `if (command === 'dragged_file_paths') return ['/Users/you/old.md'];`);
  await dropFile(page, 'firmware.bin');
  await expect(prompt(page)).toHaveValue('firmware.bin (dropped file; PandaCode could not read it or find its path)');
  await expect.poll(() => calls(page, 'read_document')).toHaveLength(0);
});

test('a text drag is left to the webview, which inserts it at the caret', async ({ page }) => {
  await probe(page);
  const cancelled = await page.evaluate(() => ['dragover', 'drop'].map(type => {
    const data = new DataTransfer();
    data.setData('text/plain', 'Some text');
    return !document.querySelector('#prompt')!.dispatchEvent(new DragEvent(type, { dataTransfer: data, bubbles: true, cancelable: true }));
  }));
  expect(cancelled).toEqual([false, false]);
  await expect(chips(page)).toHaveCount(0);
});

test('a dragged link can land in the prompt but never navigates the window', async ({ page }) => {
  await probe(page);
  const cancelled = await page.evaluate(() => ['#transcript', '#prompt'].map(selector => {
    const data = new DataTransfer();
    data.setData('text/uri-list', 'https://example.com/');
    return !document.querySelector(selector)!.dispatchEvent(new DragEvent('dragover', { dataTransfer: data, bubbles: true, cancelable: true }));
  }));
  expect(cancelled).toEqual([true, false]);
});

test('a browser drop that cannot be read inserts the file name with a note', async ({ page }) => {
  await probe(page);
  await page.evaluate(() => {
    const data = new DataTransfer();
    data.items.add(new File([new Uint8Array([0, 1, 2])], 'firmware.bin', { type: 'application/octet-stream' }));
    document.dispatchEvent(new DragEvent('dragenter', { dataTransfer: data, bubbles: true }));
    document.dispatchEvent(new DragEvent('drop', { dataTransfer: data, bubbles: true, cancelable: true }));
  });
  await expect(prompt(page)).toHaveValue(/^firmware\.bin \(dropped file; /);
  await expect(page.locator('#toast')).toContainText('Inserted name for firmware.bin');
  await expect(chips(page)).toHaveCount(0);
});

test('a failed send restores the attachments to the composer', async ({ page }) => {
  await probe(page, `if (command === 'send_message') throw new Error('Harness is offline.');`);
  await attachButton(page).click();
  await attachMenu(page).getByRole('menuitem', { name: /Attach a folder…/ }).click();
  await expect(chips(page)).toHaveCount(1);
  await prompt(page).fill('Try this');
  await page.keyboard.press('Enter');
  await expect(page.locator('#toast')).toContainText('Harness is offline.');
  await expect(chips(page)).toHaveCount(1);
  await expect(chips(page).first()).toContainText('orbit-design/');
  await expect(prompt(page)).toHaveValue('Try this');
});

test('folders appear in the @ mention picker and insert a trailing slash', async ({ page }) => {
  await probe(page);
  await prompt(page).fill('Look at @compon');
  const picker = page.getByRole('dialog', { name: 'Mention a file' });
  await expect(picker).toBeVisible();
  const folder = picker.getByRole('option', { name: /components\/ Project root|components\/ src/ });
  await expect(folder).toBeVisible();
  await expect(picker.locator('.file-mention-status')).toContainText('1 folder');
  await folder.click();
  await expect(prompt(page)).toHaveValue('Look at @src/components/ ');
});

test('attachments stay with their task while you switch tasks', async ({ page }) => {
  await probe(page);
  await attachButton(page).click();
  await attachMenu(page).getByRole('menuitem', { name: /Attach a folder…/ }).click();
  await expect(chips(page)).toHaveCount(1);
  await page.locator('.task-item[data-id="session-2"]').click();
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-2');
  await expect(chips(page)).toHaveCount(0);
  await page.locator('.task-item[data-id="session-1"]').click();
  await expect(chips(page)).toHaveCount(1);
  await expect(chips(page).first()).toContainText('orbit-design/');
});

// A draft's attachments are kept with its text (issue #413), so a restart brings them back whole.
const storedDraft = (page: Page, key: string) => page.evaluate(name => localStorage.getItem(name), key);
const seedDraft = (page: Page, record: unknown) => page.addInitScript(value => {
  if (sessionStorage.getItem('seeded-draft')) return;
  sessionStorage.setItem('seeded-draft', '1');
  localStorage.setItem('pandacode.draft:session-1', JSON.stringify(value));
}, record);
const image = (extra: Record<string, unknown> = {}) => ({ kind: 'image', id: '11111111-1111-4111-8111-111111111111', name: 'screenshot.png', width: 640, height: 400, thumbnail: 'data:image/jpeg;base64,/9j/4AAQSkZJRg==', source: 'paste', ...extra });

test('an image and a document attached to a draft are written beside its text', async ({ page }) => {
  await probe(page);
  await prompt(page).focus();
  await page.keyboard.type('not sent yet');
  await pasteImage(page, 'kept.png');
  await expect(chips(page)).toHaveCount(1);
  await expect.poll(async () => JSON.parse(await storedDraft(page, 'pandacode.draft:session-1') ?? '{}')).toMatchObject({ text: 'not sent yet' });
  const record = JSON.parse((await storedDraft(page, 'pandacode.draft:session-1'))!);
  expect(record.a).toHaveLength(1);
  expect(record.a[0]).toMatchObject({ kind: 'image', name: 'kept.png', source: 'paste' });
  expect(record.a[0]).not.toHaveProperty('missing');
  // Sending removes the record at once, so a restart cannot bring the sent image back.
  await prompt(page).press('Enter');
  await expect.poll(() => storedDraft(page, 'pandacode.draft:session-1')).toBeNull();
});

test('a restart restores a draft’s image with its chip, in order, and a pruned capture shows File missing', async ({ page }) => {
  await probe(page);
  await seedDraft(page, { t: Date.now(), text: 'still here', a: [image()] });
  await page.goto('/');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  await expect(prompt(page)).toHaveValue('still here');
  await expect(chips(page)).toHaveCount(1);
  await expect(chips(page).first()).toContainText('screenshot.png');
  await expect(chips(page).first()).not.toHaveAttribute('data-missing', 'true');
  // The restored chip shows the stored thumbnail without asking the registry again.
  await expect(chips(page).first().locator('img')).toHaveAttribute('src', /^data:image\/jpeg;base64,/);
});

test('a restored image whose capture was pruned stays as a File missing chip that is never sent', async ({ page }) => {
  // The preview answers prompt_image only for well-formed ids the registry still has; a probe hook can answer null.
  await probe(page, `if (command === 'prompt_image') return null;`);
  await seedDraft(page, { t: Date.now(), text: '', a: [image()] });
  await page.goto('/');
  await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-1');
  const missing = page.locator('#attachments .prompt-chip[data-missing="true"]');
  await expect(missing).toHaveCount(1);
  await expect(missing).toContainText('File missing');
  await expect(missing.locator('img')).toHaveCount(0);
  await prompt(page).fill('what changed?');
  await prompt(page).press('Enter');
  const sent = await calls(page, 'send_message');
  expect(sent.at(-1)?.args.text ?? sent.at(-1)?.args.prompt ?? '').not.toContain('Attached image');
  expect(sent.at(-1)?.args.imageIds ?? []).toEqual([]);
});

test('Enter during a mixed paste sends the inserted file name with the message, once', async ({ page }) => {
  await probe(page, `if (command === 'import_prompt_image') await new Promise(resolve => { window.__releaseImport = resolve; });`);
  await prompt(page).fill('Review these.');
  await page.evaluate(base64 => {
    const data = new DataTransfer();
    data.items.add(new File([Uint8Array.from(atob(base64), c => c.charCodeAt(0))], 'shot.png', { type: 'image/png' }));
    data.items.add(new File(['%PDF\0binary'], 'report.pdf', { type: 'application/pdf' }));
    document.querySelector('#prompt')!.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
  }, PNG);
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseImport)).toBe('function');
  await prompt(page).focus();
  await page.keyboard.press('Enter');
  await page.evaluate(() => (window as any).__releaseImport());
  await expect.poll(() => calls(page, 'send_message')).toHaveLength(1);
  const sent = (await calls(page, 'send_message'))[0].args;
  expect(sent.text).toMatch(/^Review these\. report\.pdf \(pasted file, content not attached\)\n/);
  expect(sent.imageIds).toHaveLength(1);
  await expect(prompt(page)).toHaveValue('');
});

const HELD_IMPORT = `if (command === 'import_prompt_image' && window.__holdImport !== false) await new Promise(resolve => { window.__releaseImport = resolve; });`;
/** Pastes the given files at once; images hold in import_prompt_image until `releaseImport`. */
async function pasteFiles(page: Page, files: { name: string; type: string; text?: string }[]): Promise<void> {
  await page.evaluate(([base64, files]) => {
    const data = new DataTransfer();
    for (const file of files) data.items.add(new File([file.text ?? Uint8Array.from(atob(base64), c => c.charCodeAt(0))], file.name, { type: file.type }));
    document.querySelector('#prompt')!.dispatchEvent(new ClipboardEvent('paste', { clipboardData: data, bubbles: true, cancelable: true }));
  }, [PNG, files] as const);
}
const MIXED = [{ name: 'shot.png', type: 'image/png' }, { name: 'report.pdf', type: 'application/pdf', text: '%PDF\0binary' }];
const NAME = 'report.pdf (pasted file, content not attached)';
async function enterThenRelease(page: Page, between?: () => Promise<void>): Promise<void> {
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseImport)).toBe('function');
  await page.locator('#prompt').focus();
  await page.keyboard.press('Enter');
  await between?.();
  await page.evaluate(() => (window as any).__releaseImport());
}
const count = (text: string, part: string) => text.split(part).length - 1;

test('a slash command sent during a mixed paste runs bare and the file name goes back to the composer', async ({ page }) => {
  await probe(page, HELD_IMPORT);
  await prompt(page).fill('/export ');
  await pasteFiles(page, MIXED);
  await enterThenRelease(page);
  await expect.poll(() => calls(page, 'resolve_slash_command')).toHaveLength(1);
  expect((await calls(page, 'resolve_slash_command'))[0].args.text).toBe('/export');
  await expect.poll(() => page.locator('#prompt').inputValue()).toContain(NAME);
  expect(count(await page.locator('#prompt').inputValue(), NAME)).toBe(1);
  expect(await calls(page, 'send_message')).toHaveLength(0);
});

test('a draft edited while a mixed paste settles is not sent and keeps the file name once', async ({ page }) => {
  await probe(page, HELD_IMPORT);
  await prompt(page).fill('Review these.');
  await pasteFiles(page, MIXED);
  await enterThenRelease(page, () => page.keyboard.type(' More.'));
  await expect.poll(() => prompt(page).inputValue()).toContain(NAME);
  const value = await prompt(page).inputValue();
  expect(value).toContain('Review these. More.');
  expect(count(value, NAME)).toBe(1);
  expect(await calls(page, 'send_message')).toHaveLength(0);
});

test('Enter during a mixed paste while the agent runs queues the file name once', async ({ page }) => {
  await probe(page, `if (!window.__madeRunning) { window.__madeRunning = true; session('session-1').status = 'running'; }\n${HELD_IMPORT}`);
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
  await prompt(page).fill('Review these.');
  await pasteFiles(page, MIXED);
  await enterThenRelease(page);
  await expect.poll(() => calls(page, 'queue_add')).toHaveLength(1);
  const queued = (await calls(page, 'queue_add'))[0].args.text;
  expect(queued).toContain('Review these.');
  expect(count(queued, NAME)).toBe(1);
  expect(await calls(page, 'send_message')).toHaveLength(0);
});

test('a duplicate refusal during Enter is reported and the message still sends', async ({ page }) => {
  await probe(page, HELD_IMPORT);
  await page.evaluate(() => { (window as any).__holdImport = false; });
  await pasteFiles(page, [{ name: 'first.png', type: 'image/png' }, { name: 'notes.md', type: 'text/markdown', text: '# Notes' }]);
  await expect(chips(page)).toHaveCount(2);
  await page.evaluate(() => { (window as any).__holdImport = true; });
  await prompt(page).fill('Review these.');
  await pasteFiles(page, [{ name: 'shot.png', type: 'image/png' }, { name: 'notes.md', type: 'text/markdown', text: '# Notes' }]);
  await enterThenRelease(page);
  await expect(page.locator('#toast')).toContainText('notes.md is already attached.');
  await expect.poll(() => calls(page, 'send_message')).toHaveLength(1);
  await expect(page.locator('#toast')).not.toContainText('Message not sent');
});

test('an image past the cap during Enter holds the send, keeps the draft and says it was not sent', async ({ page }) => {
  await probe(page, HELD_IMPORT);
  await page.evaluate(() => { (window as any).__holdImport = false; });
  for (let index = 0; index < 4; index++) await pasteImage(page, `shot-${index}.png`);
  await expect(chips(page)).toHaveCount(4);
  await page.evaluate(() => { (window as any).__holdImport = true; });
  await prompt(page).fill('Look.');
  await pasteFiles(page, [{ name: 'extra.png', type: 'image/png' }]);
  await enterThenRelease(page);
  await expect(page.locator('#toast')).toContainText('Attach up to 4 images per message, including browser screenshots. Message not sent.');
  await expect(prompt(page)).toHaveValue('Look.');
  expect(await calls(page, 'send_message')).toHaveLength(0);
});

/** Counts every error toast raised with `Message not sent.` (report logs each one). */
function heldReports(page: Page): () => number {
  let seen = 0;
  page.on('console', message => { if (message.type() === 'error' && message.text().includes('Message not sent.')) seen++; });
  return () => seen;
}

test('a held mixed paste leaves Message not sent as the last toast, not the inserted-name notice', async ({ page }) => {
  await probe(page, HELD_IMPORT);
  await page.evaluate(() => { (window as any).__holdImport = false; });
  for (let index = 0; index < 4; index++) await pasteImage(page, `shot-${index}.png`);
  await expect(chips(page)).toHaveCount(4);
  await page.evaluate(() => { (window as any).__holdImport = true; });
  await prompt(page).fill('Look.');
  await pasteFiles(page, [{ name: 'extra.png', type: 'image/png' }, MIXED[1]]);
  await enterThenRelease(page);
  await expect.poll(() => prompt(page).inputValue()).toContain(NAME);
  await expect(page.locator('#toast')).toContainText('Attach up to 4 images per message, including browser screenshots. Message not sent.');
  await expect(page.locator('#toast')).not.toContainText('Inserted');
  expect(count(await prompt(page).inputValue(), NAME)).toBe(1);
  expect(await calls(page, 'send_message')).toHaveLength(0);
});

test('a dropped path that settles after Cmd/Ctrl+Enter steers with the message, once', async ({ page }) => {
  await probe(page, `if (!window.__madeRunning) { window.__madeRunning = true; session('session-1').status = 'running'; }
    if (command === 'describe_folder') await new Promise(resolve => { window.__releaseImport = resolve; });`);
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
  await prompt(page).fill('Look at');
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/Users/you/Downloads/build.zip'] })));
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseImport)).toBe('function');
  await prompt(page).focus();
  await page.keyboard.press('ControlOrMeta+Enter');
  await page.evaluate(() => (window as any).__releaseImport());
  await expect.poll(() => calls(page, 'steer_task')).toHaveLength(1);
  const steered = (await calls(page, 'steer_task'))[0].args.text;
  expect(steered).toBe('Look at /Users/you/Downloads/build.zip');
  await expect(prompt(page)).toHaveValue('');
});

test('a thread switch while a mixed paste settles keeps the file name once in the first thread’s draft', async ({ page }) => {
  await probe(page, HELD_IMPORT);
  await prompt(page).fill('Review these.');
  await pasteFiles(page, MIXED);
  await enterThenRelease(page, async () => {
    await page.locator('.task-item[data-id="session-2"]').click();
    await expect(page.locator('.task-item.selected')).toHaveAttribute('data-id', 'session-2');
  });
  await expect.poll(() => storedDraft(page, 'pandacode.draft:session-1')).toContain('report.pdf (pasted file');
  await expect(prompt(page)).not.toHaveValue(/report\.pdf/);
  await page.locator('.task-item[data-id="session-1"]').click();
  await expect(prompt(page)).toHaveValue(/Review these\./);
  expect(count(await prompt(page).inputValue(), NAME)).toBe(1);
  expect(await calls(page, 'send_message')).toHaveLength(0);
});

test('a file dropped after Enter waits for the next draft instead of riding with the send', async ({ page }) => {
  await probe(page, HELD_IMPORT);
  await prompt(page).fill('Review these.');
  await pasteFiles(page, [MIXED[0]]);
  await enterThenRelease(page, async () => {
    await dropFile(page, 'firmware.bin');
    await expect.poll(() => page.evaluate(() => (window as any).__attachCalls.filter((entry: any) => entry.command === 'dragged_file_paths').length)).toBe(1);
  });
  await expect.poll(() => calls(page, 'send_message')).toHaveLength(1);
  expect((await calls(page, 'send_message'))[0].args.text).not.toContain('firmware.bin');
  await expect(prompt(page)).toHaveValue(/^firmware\.bin \(dropped file; /);
});

test('a file name inserted with the caret mid-draft goes after the text, never inside it', async ({ page }) => {
  await probe(page, HELD_IMPORT);
  await prompt(page).fill('Review these.');
  await page.locator('#prompt').evaluate((field: HTMLTextAreaElement) => field.setSelectionRange(6, 6));
  await pasteFiles(page, MIXED);
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseImport)).toBe('function');
  await page.locator('#prompt').evaluate((field: HTMLTextAreaElement) => { field.focus(); field.setSelectionRange(6, 6); });
  await page.keyboard.press('Enter');
  await page.evaluate(() => (window as any).__releaseImport());
  await expect.poll(() => calls(page, 'send_message')).toHaveLength(1);
  expect((await calls(page, 'send_message'))[0].args.text).toMatch(/^Review these\. report\.pdf \(pasted file, content not attached\)\n/);
});

test('an import that failed before Enter while its batch still runs says Message not sent on every Enter', async ({ page }) => {
  await probe(page, `if (command === 'import_prompt_image') { if (args.name === 'bad.png') throw new Error('Could not decode bad.png'); await new Promise(resolve => { window.__releaseImport = resolve; }); }`);
  const held = heldReports(page);
  await prompt(page).fill('Look.');
  await pasteFiles(page, [{ name: 'bad.png', type: 'image/png' }, { name: 'good.png', type: 'image/png' }]);
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseImport)).toBe('function');
  await expect(page.locator('#toast')).toContainText('Could not decode bad.png');
  await page.locator('#prompt').focus();
  await page.keyboard.press('Enter');
  await expect(page.locator('#toast')).toContainText('Could not decode bad.png. Message not sent.');
  await expect.poll(held).toBe(1);
  await page.keyboard.press('Enter');
  await expect.poll(held).toBe(2);
  await page.evaluate(() => (window as any).__releaseImport());
  await expect(chips(page)).toHaveCount(1);
  await expect(page.locator('#toast')).toContainText('Message not sent.');
  await expect(prompt(page)).toHaveValue('Look.');
  expect(await calls(page, 'send_message')).toHaveLength(0);
});

test('a native clipboard image error during Enter holds the send and says it was not sent', async ({ page }) => {
  await probe(page, `if (command === 'read_clipboard_image') { await new Promise(resolve => { window.__releaseImport = resolve; }); throw new Error('Each image must be 24 MB or smaller.'); }`);
  await prompt(page).fill('Look.');
  await prompt(page).focus();
  expect(await pasteWithoutFiles(page)).toBe(true);
  await enterThenRelease(page);
  await expect(page.locator('#toast')).toContainText('Each image must be 24 MB or smaller. Message not sent.');
  await expect(prompt(page)).toHaveValue('Look.');
  expect(await calls(page, 'send_message')).toHaveLength(0);
});

test('a file name added while the caret is mid-draft keeps the caret where the user is typing', async ({ page }) => {
  await probe(page, HELD_IMPORT);
  await prompt(page).fill('Look at this for me');
  await pasteFiles(page, MIXED);
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseImport)).toBe('function');
  await page.locator('#prompt').evaluate((field: HTMLTextAreaElement) => { field.focus(); field.setSelectionRange(7, 7); });
  await page.evaluate(() => (window as any).__releaseImport());
  await expect.poll(() => prompt(page).inputValue()).toContain(NAME);
  await page.keyboard.type('X');
  await expect(prompt(page)).toHaveValue(`Look atX this for me ${NAME}`);
});

test('a second import that settles after the first held the send leaves Message not sent as the last toast', async ({ page }) => {
  await probe(page, `${HELD_IMPORT}\nif (command === 'describe_folder' && String(args.path).endsWith('/docs')) await new Promise(resolve => { window.__releaseFolder = resolve; });`);
  await page.evaluate(() => { (window as any).__holdImport = false; });
  for (let index = 0; index < 4; index++) await pasteImage(page, `shot-${index}.png`);
  await expect(chips(page)).toHaveCount(4);
  await page.evaluate(() => { (window as any).__holdImport = true; });
  await prompt(page).fill('Look.');
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/Users/you/extra.png'] })));
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseImport)).toBe('function');
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('pandacode-preview-drop', { detail: ['/Users/you/docs'] })));
  await expect.poll(() => page.evaluate(() => typeof (window as any).__releaseFolder)).toBe('function');
  await page.locator('#prompt').focus();
  await page.keyboard.press('Enter');
  await page.evaluate(() => (window as any).__releaseImport());
  await expect(page.locator('#toast')).toContainText('Attach up to 4 images per message, including browser screenshots. Message not sent.');
  await page.evaluate(() => (window as any).__releaseFolder());
  await expect(chips(page)).toHaveCount(5);
  await expect(page.locator('#toast')).toContainText('Message not sent.');
  await expect(page.locator('#toast')).not.toContainText('Attached');
  expect(await calls(page, 'send_message')).toHaveLength(0);
});

test('without a waiting send one toast leads with the refusal and still names the paste’s inserted file', async ({ page }) => {
  await probe(page);
  for (let index = 0; index < 4; index++) await pasteImage(page, `shot-${index}.png`);
  await expect(chips(page)).toHaveCount(4);
  // Record every text the toast shows from here on: the refusal must show once, never alone first.
  await page.evaluate(() => {
    const seen: string[] = (window as any).__toastTexts = [];
    const read = () => { const text = document.querySelector('#toast .toast-text')?.firstChild?.textContent ?? ''; if (text && text !== seen.at(-1)) seen.push(text); };
    new MutationObserver(read).observe(document.querySelector('#toast')!, { subtree: true, childList: true, characterData: true });
  });
  await pasteFiles(page, [{ name: 'extra.png', type: 'image/png' }, MIXED[1]]);
  await expect.poll(() => prompt(page).inputValue()).toContain(NAME);
  await expect(page.locator('#toast')).toContainText('Attach up to 4 images per message, including browser screenshots. Inserted name for report.pdf.');
  await expect(chips(page)).toHaveCount(4);
  expect(await page.evaluate(() => (window as any).__toastTexts)).toEqual(['Attach up to 4 images per message, including browser screenshots. Inserted name for report.pdf.']);
});

test('/wake during a mixed paste while the agent runs leaves only the file name in the composer', async ({ page }) => {
  await probe(page, `if (!window.__madeRunning) { window.__madeRunning = true; session('session-1').status = 'running'; }\n${HELD_IMPORT}`);
  await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeVisible();
  await prompt(page).fill('/wake 5m');
  await pasteFiles(page, MIXED);
  await enterThenRelease(page);
  await expect.poll(() => prompt(page).inputValue()).toContain(NAME);
  await expect(prompt(page)).toHaveValue(NAME);
  expect(await calls(page, 'queue_add')).toHaveLength(0);
});
