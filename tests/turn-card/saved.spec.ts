import { expect, test, type Locator, type Page } from '@playwright/test';
import { agentTurns, exposePreviewMessages } from '../transcript-fixtures';
import { cards, open, transcript } from './helpers';

test('saved turns: header sentence and time, clamped reply, footer only with changes', async ({ page }) => {
  const errors = await open(page);
  const [short, long] = [cards(page).nth(0), cards(page).nth(1)];
  await expect(short.locator('.turn-activity-label')).toHaveText('Replied');
  await expect(short.locator('.turn-card-time')).toHaveText('4s');
  await expect(short.locator('.turn-card-foot')).toHaveCount(0);
  await expect(short.locator('.turn-card-more')).toBeHidden();
  await expect(long.locator('.turn-activity-label')).toContainText(/read 2 files/i);
  await expect(long.locator('.turn-card-time')).toHaveText('1h 30m 10s');
  // The header opens the step trace inside the card.
  const header = long.locator('.turn-activity-summary');
  await expect(long.locator('.turn-activity-body')).toBeHidden();
  await header.click();
  await expect(long.locator('details.turn-activity')).toHaveAttribute('open', '');
  await expect(long.locator('.turn-activity-body details.tool-trace')).toHaveCount(3);
  await header.click();
  const foot = long.locator('.turn-card-foot');
  await expect(foot).toContainText('3 changed files');
  await expect(foot.locator('.change-additions')).toHaveText('+6');
  await expect(foot.locator('.change-deletions')).toHaveText('−2');
  await expect(foot.locator('.change-dots>span')).toHaveCount(5);
  expect(errors).toEqual([]);
});

test('history beginning with only changes still shows a turn card', async ({ page }) => {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const marker = 'async function invoke(command, args) {';
    expect(source).toContain(marker);
    await route.fulfill({ response, body: source.replace(marker, `${marker}
      if (command === 'get_messages' && args.sessionId === 'session-2') return { hasOlder: false, messages: [{
        id: 401, sessionId: 'session-2', role: 'changes', content: '', createdAt: 4000,
        turnChanges: { attributed: true, id: 'changes-only', files: [{ path: 'src/main.ts', status: 'modified', additions: 1, deletions: 0 }],
          additions: 1, deletions: 0, truncated: false, concurrent: false },
      }] };
    `) });
  });
  await page.goto('/');
  await page.locator('.task-item[data-id="session-2"]').click();
  await expect(cards(page)).toHaveCount(1);
  await expect(cards(page).locator('.turn-card-head')).toHaveText('Worked');
  await expect(cards(page).locator('.turn-card-foot')).toContainText('1 changed file');
  await expect(transcript(page).locator('.turn-changes:not(.turn-card *)')).toHaveCount(0);
});

test('find in thread opens a clamped reply when the match is past its clamp', async ({ page }) => {
  await open(page);
  const reply = cards(page).nth(1).locator('.turn-card-reply');
  await expect(reply).not.toHaveAttribute('data-open', '');
  await page.keyboard.press('ControlOrMeta+f');
  await page.getByRole('search').getByRole('searchbox', { name: 'Find in thread', exact: true }).fill('an incremental update would avoid the rebuild');
  await expect(page.getByRole('search').locator('.thread-find-count')).toHaveText('1 of 1');
  await expect(reply).toHaveAttribute('data-open', '');
  await expect(reply.locator('.turn-card-more')).toHaveText('Show less');
});

test('Read more expands and collapses the reply, by pointer and keyboard', async ({ page }) => {
  await open(page);
  const reply = cards(page).nth(1).locator('.turn-card-reply');
  const body = reply.locator('.turn-card-reply-body'), more = reply.locator('.turn-card-more');
  await expect(more).toBeVisible();
  await expect(more).toHaveAttribute('aria-expanded', 'false');
  expect(await more.getAttribute('aria-controls')).toBe(await body.getAttribute('id'));
  const clamped = (await body.boundingBox())!.height;
  await more.click();
  await expect(more).toHaveText('Show less');
  await expect(more).toHaveAttribute('aria-expanded', 'true');
  await expect.poll(async () => (await body.boundingBox())!.height).toBeGreaterThan(clamped + 40);
  await expect(reply).toContainText('an incremental update would avoid the rebuild entirely');
  await more.focus();
  await page.keyboard.press('Enter');
  await expect(more).toHaveText('Read more');
  await expect.poll(async () => Math.round((await body.boundingBox())!.height)).toBe(Math.round(clamped));
  await page.keyboard.press('Space');
  await expect(more).toHaveAttribute('aria-expanded', 'true');
});

test('Read more expands and collapses the reply and updates the Tab order of code below the clamp', async ({ page }) => {
  const line = 'long_code_'.repeat(100);
  const blocks = '\n\n```txt\n' + line + '\n```\n\n```ui\n'
    + JSON.stringify({ type: 'custom', html: '<pre>' + line + '</pre>' }) + '\n```';
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const end = 'an incremental update would avoid the rebuild entirely.';
    expect(source).toContain(end);
    await route.fulfill({ response, body: source.replace(end, end + JSON.stringify(blocks).slice(1, -1)) });
  });
  await open(page);
  const reply = cards(page).nth(1).locator('.turn-card-reply');
  const plain = reply.locator('.markdown pre').filter({ hasText: line }).first();
  const custom = reply.locator('pandacode-ui .gu-custom pre');
  const more = reply.locator('.turn-card-more');
  await expect(more).toHaveText('Read more');
  await expect(custom).toBeAttached({ timeout: 20_000 });
  for (const pre of [plain, custom]) {
    await expect.poll(() => pre.evaluate(el => el.scrollWidth > el.clientWidth + 1)).toBe(true);
    const body = await reply.locator('.turn-card-reply-body').boundingBox();
    expect((await pre.boundingBox())!.y).toBeGreaterThanOrEqual(body!.y + body!.height);
  }
  await reply.evaluate(el => {
    const before = document.createElement('input'), after = document.createElement('input');
    before.id = 'before-reply-code';
    after.id = 'after-reply-code';
    // Take the surrounding controls out of the probe. Keep the real code and its ancestors intact.
    for (const button of el.querySelectorAll('button')) button.tabIndex = -1;
    const body = el.querySelector('.turn-card-reply-body')!;
    body.prepend(before);
    body.after(after);
  });
  const before = reply.locator('#before-reply-code'), after = reply.locator('#after-reply-code');
  await before.focus();
  await page.keyboard.press('Tab');
  await expect(after).toBeFocused();

  await more.click();
  await expect(more).toHaveText('Show less');
  for (const pre of [plain, custom]) await expect(pre).toHaveAttribute('tabindex', '0');
  await before.focus();
  await page.keyboard.press('Tab');
  await expect(plain).toBeFocused();
  // WebKit's default keyboard mode skips buttons. Start from Copy code in either browser to check the next block.
  await reply.getByRole('button', { name: 'Copy code' }).focus();
  await page.keyboard.press('Tab');
  await expect(custom).toBeFocused();

  await more.click();
  await expect(more).toHaveText('Read more');
  for (const pre of [plain, custom]) await expect(pre).not.toHaveAttribute('tabindex');
  await before.focus();
  await page.keyboard.press('Tab');
  await expect(after).toBeFocused();
});

async function insertReplyMarkdown(page: Page, markdown: string, position: 'start' | 'end'): Promise<Locator> {
  await page.route('**/src/preview.ts*', async route => {
    const response = await route.fetch(), source = await response.text();
    const anchor = position === 'start' ? 'Search now responds as you type.' : 'an incremental update would avoid the rebuild entirely.';
    const insert = JSON.stringify(markdown).slice(1, -1);
    expect(source).toContain(anchor);
    await route.fulfill({ response, body: source.replace(anchor, position === 'start' ? insert + anchor : anchor + insert) });
  });
  await open(page);
  return cards(page).nth(1).locator('.turn-card-reply');
}

async function bracketReplyCode(reply: Locator): Promise<void> {
  await reply.evaluate(node => {
    // Keep the real code controls and skip unrelated light-DOM controls during the keyboard probe.
    for (const el of node.querySelectorAll<HTMLElement>('a, button, summary')) el.tabIndex = -1;
    const body = node.querySelector('.turn-card-reply-body')!;
    const before = document.createElement('input'), after = document.createElement('input');
    before.id = 'before-reply-code';
    after.id = 'after-reply-code';
    body.before(before);
    body.after(after);
  });
}

test('Read more expands and collapses the reply after a disclosure pushes fenced code below the clamp', async ({ page, browserName }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const line = 'long_code_'.repeat(100), prose = 'Opening the disclosure moves the code below the clamp.\n\n'.repeat(6);
  const reply = await insertReplyMarkdown(page, `<details>\n<summary>More context</summary>\n\n${prose}</details>\n\n\`\`\`txt\n${line}\n\`\`\`\n\n`, 'start');
  const body = reply.locator('.turn-card-reply-body'), more = reply.locator('.turn-card-more');
  const code = body.locator('pandacode-code'), pre = code.locator('pre'), copy = code.locator('button[aria-label="Copy code"]');
  const summary = body.locator('summary').filter({ hasText: 'More context' });
  const before = reply.locator('#before-reply-code'), after = reply.locator('#after-reply-code');
  const tab = browserName === 'webkit' ? 'Alt+Tab' : 'Tab';
  await expect(more).toHaveText('Read more');
  await expect(pre).toHaveAttribute('tabindex', '0');
  await bracketReplyCode(reply);
  await before.focus();
  await page.keyboard.press(tab);
  await expect(pre).toBeFocused();
  await page.keyboard.press(tab);
  await expect(copy).toBeFocused();

  await summary.click();
  await expect(body.locator('details')).toHaveAttribute('open');
  await expect(more).toHaveText('Read more');
  const clamp = (await body.boundingBox())!;
  expect((await pre.boundingBox())!.y).toBeGreaterThan(clamp.y + clamp.height);
  await expect(code).toHaveAttribute('inert');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(after).toBeFocused();

  await more.click();
  await expect(pre).toHaveAttribute('tabindex', '0');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(pre).toBeFocused();
  await page.keyboard.press(tab);
  await expect(copy).toBeFocused();
});

test('Read more expands and collapses the reply around generated code and its Copy button', async ({ page, browserName }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const spec = { type: 'code', file: 'generated.txt', code: 'long_code_'.repeat(100) };
  const reply = await insertReplyMarkdown(page, `\n\n\`\`\`ui\n${JSON.stringify(spec)}\n\`\`\``, 'end');
  const body = reply.locator('.turn-card-reply-body'), more = reply.locator('.turn-card-more');
  const code = body.locator('pandacode-ui .gu-code'), pre = code.locator('pre'), copy = code.locator('.gu-copy');
  const before = reply.locator('#before-reply-code'), after = reply.locator('#after-reply-code');
  const tab = browserName === 'webkit' ? 'Alt+Tab' : 'Tab';
  await expect(more).toHaveText('Read more');
  await expect(copy).toBeAttached();
  await bracketReplyCode(reply);
  const clamp = (await body.boundingBox())!;
  expect((await copy.boundingBox())!.y).toBeGreaterThan(clamp.y + clamp.height);
  await expect(code).toHaveAttribute('inert');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(after).toBeFocused();

  await more.click();
  await expect(pre).toHaveAttribute('tabindex', '0');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(copy).toBeFocused();
  await page.keyboard.press(tab);
  await expect(pre).toBeFocused();

  await more.click();
  await expect(code).toHaveAttribute('inert');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(after).toBeFocused();
});

test('Read more expands and collapses the reply around a standalone generated toggle', async ({ page, browserName }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const spec = {
    type: 'custom',
    html: '<button data-ui-toggle=".context">Show context</button><div class="context" hidden>Extra context</div><button inert>Author disabled</button>',
  };
  const reply = await insertReplyMarkdown(page, `\n\n\`\`\`ui\n${JSON.stringify(spec)}\n\`\`\``, 'end');
  const body = reply.locator('.turn-card-reply-body'), more = reply.locator('.turn-card-more');
  const custom = body.locator('pandacode-ui .gu-custom');
  const toggle = custom.locator('[data-ui-toggle]'), panel = custom.locator('.context');
  const authoredInert = custom.locator('button', { hasText: 'Author disabled' });
  const before = reply.locator('#before-reply-code'), after = reply.locator('#after-reply-code');
  const tab = browserName === 'webkit' ? 'Alt+Tab' : 'Tab';
  await expect(more).toHaveText('Read more');
  await expect(toggle).toBeAttached();
  await bracketReplyCode(reply);
  const clamp = (await body.boundingBox())!;
  expect((await toggle.boundingBox())!.y).toBeGreaterThanOrEqual(clamp.y + clamp.height);
  await expect(toggle).toHaveAttribute('inert');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(after).toBeFocused();
  await toggle.evaluate((node: HTMLButtonElement) => node.focus());
  await expect(after).toBeFocused();
  await page.keyboard.press('Space');
  await expect(panel).toBeHidden();

  await more.click();
  await expect(toggle).not.toHaveAttribute('inert');
  await expect(authoredInert).toHaveAttribute('inert');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(toggle).toBeFocused();
  await page.keyboard.press('Space');
  await expect(panel).toBeVisible();

  await more.click();
  await expect(toggle).toHaveAttribute('inert');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(after).toBeFocused();
});

test('Read more expands and collapses the reply around code moved by grouped Shadow DOM disclosures', async ({ page, browserName }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const spec = {
    type: 'custom',
    css: '.context{height:12em}pre{margin:0}',
    html: `<details name="context"><summary>Earlier context</summary><div class="context">Earlier</div></details>
      <div class="gu-code"><button>Copy code</button><pre><code>${'long_code_'.repeat(100)}</code></pre></div>
      <details name="context" open><summary>Later context</summary><div class="context">Later</div></details>`,
  };
  const reply = await insertReplyMarkdown(page, `\n\n\`\`\`ui\n${JSON.stringify(spec)}\n\`\`\`\n\n`, 'start');
  const body = reply.locator('.turn-card-reply-body'), content = body.locator('.turn-card-reply-content');
  const custom = body.locator('pandacode-ui .gu-custom'), code = custom.locator('.gu-code');
  const pre = code.locator('pre'), copy = code.getByRole('button', { name: 'Copy code', includeHidden: true });
  const [earlier, later] = [custom.locator('details').nth(0), custom.locator('details').nth(1)];
  const before = reply.locator('#before-reply-code'), after = reply.locator('#after-reply-code');
  const tab = browserName === 'webkit' ? 'Alt+Tab' : 'Tab';
  await expect(reply.locator('.turn-card-more')).toHaveText('Read more');
  await expect(pre).toHaveAttribute('tabindex', '0');
  await expect(later).toHaveAttribute('open');
  await bracketReplyCode(reply);
  for (const summary of await custom.locator('summary').all()) await summary.evaluate((node: HTMLElement) => { node.tabIndex = -1; });
  await before.focus();
  await page.keyboard.press(tab);
  await expect(copy).toBeFocused();
  await page.keyboard.press(tab);
  await expect(pre).toBeFocused();

  const height = (await content.boundingBox())!.height;
  await earlier.locator('summary').click();
  await expect(earlier).toHaveAttribute('open');
  await expect(later).not.toHaveAttribute('open');
  expect((await content.boundingBox())!.height).toBe(height);
  const clamp = (await body.boundingBox())!;
  expect((await pre.boundingBox())!.y).toBeGreaterThan(clamp.y + clamp.height);
  await expect(pre).not.toHaveAttribute('tabindex');
  await expect(code).toHaveAttribute('inert');
  await before.focus();
  await pre.evaluate((node: HTMLElement) => node.focus());
  await copy.evaluate((node: HTMLElement) => node.focus());
  await expect(before).toBeFocused();
  await page.keyboard.press(tab);
  await expect(after).toBeFocused();
});

test('Read more expands and collapses the reply around rich HTML code below the clamp', async ({ page, browserName }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const line = 'long_code_'.repeat(100);
  const reply = await insertReplyMarkdown(page, `\n\n\`\`\`html\n<pre><code>${line}</code></pre>\n\`\`\``, 'end');
  const body = reply.locator('.turn-card-reply-body'), more = reply.locator('.turn-card-more');
  const rich = body.locator('pandacode-ui pandacode-rich-html'), pre = rich.locator('pre');
  const before = reply.locator('#before-reply-code'), after = reply.locator('#after-reply-code');
  const tab = browserName === 'webkit' ? 'Alt+Tab' : 'Tab';
  await expect(more).toHaveText('Read more');
  await expect(pre).toBeAttached({ timeout: 20_000 });
  await expect.poll(() => pre.evaluate(el => el.scrollWidth > el.clientWidth + 1)).toBe(true);
  await bracketReplyCode(reply);
  for (const summary of await body.locator('pandacode-ui summary').all()) {
    await summary.evaluate((node: HTMLElement) => { node.tabIndex = -1; });
  }
  const clamp = (await body.boundingBox())!;
  expect((await pre.boundingBox())!.y).toBeGreaterThanOrEqual(clamp.y + clamp.height);
  await expect(pre).toHaveAttribute('inert');
  await expect(pre).not.toHaveAttribute('tabindex');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(after).toBeFocused();

  await more.click();
  await expect(more).toHaveText('Show less');
  await expect(pre).not.toHaveAttribute('inert');
  await expect(pre).toHaveAttribute('tabindex', '0');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(pre).toBeFocused();
  await page.keyboard.press('ArrowRight');
  await expect.poll(() => pre.evaluate(node => node.scrollLeft)).toBeGreaterThan(0);

  await more.click();
  await expect(more).toHaveText('Read more');
  await expect(pre).toHaveAttribute('inert');
  await expect(pre).not.toHaveAttribute('tabindex');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(after).toBeFocused();
});

test('Read more expands and collapses the reply around rich HTML code moved by disclosures', async ({ page, browserName }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const html = [
    '<details name="context"><summary>Earlier context</summary><div style="height:14em">Earlier</div></details>',
    `<pre style="margin:0"><code>${'long_code_'.repeat(100)}</code></pre>`,
    '<details name="context" open><summary>Later context</summary><div style="height:14em">Later</div></details>',
  ].join('\n');
  const reply = await insertReplyMarkdown(page, `\n\n\`\`\`html\n${html}\n\`\`\`\n\n`, 'start');
  const body = reply.locator('.turn-card-reply-body'), content = body.locator('.turn-card-reply-content');
  const more = reply.locator('.turn-card-more');
  const rich = body.locator('pandacode-ui pandacode-rich-html'), pre = rich.locator('pre');
  const [earlier, later] = [rich.locator('details').nth(0), rich.locator('details').nth(1)];
  const before = reply.locator('#before-reply-code'), after = reply.locator('#after-reply-code');
  const tab = browserName === 'webkit' ? 'Alt+Tab' : 'Tab';
  await expect(more).toHaveText('Read more');
  await expect(pre).toHaveAttribute('tabindex', '0', { timeout: 20_000 });
  await expect(pre).not.toHaveAttribute('inert');
  await expect(later).toHaveAttribute('open');
  await bracketReplyCode(reply);
  for (const summary of await body.locator('pandacode-ui summary').all()) {
    await summary.evaluate((node: HTMLElement) => { node.tabIndex = -1; });
  }
  await before.focus();
  await page.keyboard.press(tab);
  await expect(pre).toBeFocused();

  const height = (await content.boundingBox())!.height;
  await earlier.locator('summary').click();
  await expect(earlier).toHaveAttribute('open');
  await expect(later).not.toHaveAttribute('open');
  expect((await content.boundingBox())!.height).toBe(height);
  const clamp = (await body.boundingBox())!;
  expect((await pre.boundingBox())!.y).toBeGreaterThan(clamp.y + clamp.height);
  await expect(pre).toHaveAttribute('inert');
  await expect(pre).not.toHaveAttribute('tabindex');
  await before.focus();
  await pre.evaluate((node: HTMLElement) => node.focus());
  await expect(before).toBeFocused();
  await page.keyboard.press(tab);
  await expect(after).toBeFocused();

  await more.click();
  await expect(more).toHaveText('Show less');
  await expect(pre).not.toHaveAttribute('inert');
  await expect(pre).toHaveAttribute('tabindex', '0');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(pre).toBeFocused();

  await more.click();
  await expect(more).toHaveText('Read more');
  await expect(pre).toHaveAttribute('inert');
  await expect(pre).not.toHaveAttribute('tabindex');
});

for (const control of ['toggle', 'tab'] as const) {
  test(`generated ${control} keeps code below the reply clamp out of the Tab order`, async ({ page, browserName }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    const controls = control === 'toggle'
      ? '<button data-ui-toggle=".context">Move context</button>'
      : '<button data-ui-tab="later">Later context</button><button data-ui-tab="earlier">Earlier context</button>';
    const spec = {
      type: 'custom',
      css: '.context{height:12em}pre{margin:0}',
      html: `${controls}<div class="context" data-ui-panel="earlier" hidden>Earlier</div>
        <div class="gu-code"><button class="gu-copy">Copy code</button><pre><code>${'long_code_'.repeat(100)}</code></pre></div>
        <div class="context" data-ui-panel="later">Later</div>`,
    };
    const reply = await insertReplyMarkdown(page, `\n\n\`\`\`ui\n${JSON.stringify(spec)}\n\`\`\`\n\n`, 'start');
    const body = reply.locator('.turn-card-reply-body'), content = body.locator('.turn-card-reply-content');
    const custom = body.locator('pandacode-ui .gu-custom'), code = custom.locator('.gu-code');
    const pre = code.locator('pre'), copy = code.locator('.gu-copy');
    const before = reply.locator('#before-reply-code'), after = reply.locator('#after-reply-code');
    const tab = browserName === 'webkit' ? 'Alt+Tab' : 'Tab';
    await expect(reply.locator('.turn-card-more')).toHaveText('Read more');
    await expect(pre).toHaveAttribute('tabindex', '0');
    await bracketReplyCode(reply);
    for (const button of await custom.locator('button:not(.gu-copy)').all()) {
      await button.evaluate((node: HTMLButtonElement) => { node.tabIndex = -1; });
    }
    const checkVisibleCodeOrder = async () => {
      await before.focus();
      await page.keyboard.press(tab);
      await expect(copy).toBeFocused();
      await page.keyboard.press(tab);
      await expect(pre).toBeFocused();
    };
    await checkVisibleCodeOrder();

    const height = (await content.boundingBox())!.height;
    const moveEarlier = custom.locator(control === 'toggle' ? '[data-ui-toggle]' : '[data-ui-tab="earlier"]');
    await moveEarlier.click();
    expect((await content.boundingBox())!.height).toBe(height);
    const clamp = (await body.boundingBox())!;
    for (const element of [pre, copy]) expect((await element.boundingBox())!.y).toBeGreaterThan(clamp.y + clamp.height);
    await expect(code).toHaveAttribute('inert');
    await expect(pre).not.toHaveAttribute('tabindex');
    await before.focus();
    await page.keyboard.press(tab);
    await expect(after).toBeFocused();

    await (control === 'toggle' ? moveEarlier : custom.locator('[data-ui-tab="later"]')).click();
    await expect(code).not.toHaveAttribute('inert');
    await expect(pre).toHaveAttribute('tabindex', '0');
    await checkVisibleCodeOrder();
  });
}

test('Read more expands and collapses the reply around a partially clipped code block', async ({ page, browserName }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const line = 'long_code_'.repeat(100);
  const blocks = `\`\`\`txt\nvisible_${line}\n\`\`\`\n\nSpacer paragraph.\n\n\`\`\`txt\nclipped_${line}\n\`\`\`\n\n`;
  const reply = await insertReplyMarkdown(page, blocks, 'start');
  const body = reply.locator('.turn-card-reply-body'), more = reply.locator('.turn-card-more');
  const visible = body.locator('pandacode-code').filter({ hasText: `visible_${line}` });
  const clipped = body.locator('pandacode-code').filter({ hasText: `clipped_${line}` });
  const pre = clipped.locator('pre'), copy = clipped.locator('button[aria-label="Copy code"]');
  await expect(more).toHaveText('Read more');
  await expect(copy).toBeAttached();
  await bracketReplyCode(reply);
  await expect(visible.locator('pre')).toHaveAttribute('tabindex', '0');
  await page.evaluate(() => document.fonts.ready);
  // Let WebKit materialize the 5 px horizontal scrollbar on the first block before calibrating the 3 px edge sliver.
  await more.click();
  await expect(more).toHaveText('Show less');
  await more.click();
  await expect(more).toHaveText('Read more');
  await body.evaluate(node => {
    const [first, second] = node.querySelectorAll('pandacode-code pre');
    const spacer = first.parentElement!.nextElementSibling as HTMLElement;
    // Measure with padding already in flow so the offset includes any margin collapse around the spacer.
    spacer.style.paddingBottom = '1px';
    const visible = node.getBoundingClientRect().bottom - second.getBoundingClientRect().top;
    spacer.style.paddingBottom = `${1 + visible - 3}px`;
  });
  await more.click();
  await expect(more).toHaveText('Show less');
  await more.click();
  await expect(more).toHaveText('Read more');
  const bounds = (await body.boundingBox())!;
  const bottom = bounds.y + bounds.height;
  const preBounds = (await pre.boundingBox())!;
  const sliver = bottom - preBounds.y;
  expect(sliver).toBeGreaterThanOrEqual(2);
  expect(sliver).toBeLessThanOrEqual(12);
  expect(preBounds.y + preBounds.height).toBeGreaterThan(bottom);
  expect((await copy.boundingBox())!.y).toBeGreaterThan(bottom);
  const visibleBounds = (await visible.boundingBox())!;
  expect(visibleBounds.y + visibleBounds.height).toBeLessThan(bottom);

  // WebKit uses Option+Tab to include buttons in the focus order.
  const tab = browserName === 'webkit' ? 'Alt+Tab' : 'Tab';
  await reply.locator('#before-reply-code').focus();
  await page.keyboard.press(tab);
  await expect(visible.locator('pre')).toBeFocused();
  await page.keyboard.press(tab);
  const visibleCopy = visible.getByRole('button', { name: 'Copy code' });
  await expect(visibleCopy).toBeFocused();
  await page.keyboard.press(tab);
  await expect(reply.locator('#after-reply-code')).toBeFocused();

  await more.click();
  await expect(more).toHaveText('Show less');
  await expect(pre).toHaveAttribute('tabindex', '0');
  await visibleCopy.focus();
  await page.keyboard.press(tab);
  await expect(pre).toBeFocused();
  await expect(pre).toHaveCSS('outline-offset', '-2px');
  await page.keyboard.press(tab);
  await expect(copy).toBeFocused();
});

test('Read more expands and collapses the reply with a two-pixel Copy button sliver', async ({ page, browserName }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const reply = await insertReplyMarkdown(page, '```txt\nvisible_copy\n```\n\nSpacer.\n\n```txt\nclipped_copy\n```\n\n', 'start');
  const body = reply.locator('.turn-card-reply-body'), more = reply.locator('.turn-card-more');
  const blocks = body.locator('pandacode-code');
  const visibleCopy = blocks.first().locator('button'), clippedCopy = blocks.nth(1).locator('button');
  await expect(more).toHaveText('Read more');
  await expect(clippedCopy).toBeAttached();
  await page.evaluate(() => document.fonts.ready);
  await bracketReplyCode(reply);
  await body.evaluate(node => {
    const [first, second] = node.querySelectorAll('pandacode-code');
    const spacer = first.nextElementSibling as HTMLElement;
    spacer.style.paddingBottom = '1px';
    const copy = second.shadowRoot!.querySelector('button')!;
    spacer.style.paddingBottom = `${node.getBoundingClientRect().bottom - copy.getBoundingClientRect().top - 1}px`;
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText: async (text: string) => { node.setAttribute('data-copied-test', text.trim()); } },
    });
  });
  await more.click();
  await expect(more).toHaveText('Show less');
  await more.click();
  await expect(more).toHaveText('Read more');

  const clamp = (await body.boundingBox())!, bottom = clamp.y + clamp.height;
  const visible = (await visibleCopy.boundingBox())!, clipped = (await clippedCopy.boundingBox())!;
  expect(visible.y).toBeGreaterThanOrEqual(clamp.y);
  expect(visible.y + visible.height).toBeLessThan(bottom);
  expect(bottom - clipped.y).toBeCloseTo(2, 0);
  expect(clipped.y + clipped.height).toBeGreaterThan(bottom);
  await expect(blocks.nth(1)).not.toHaveAttribute('inert');
  await expect(clippedCopy).toHaveAttribute('inert');

  const tab = browserName === 'webkit' ? 'Alt+Tab' : 'Tab';
  await reply.locator('#before-reply-code').focus();
  await page.keyboard.press(tab);
  await expect(visibleCopy).toBeFocused();
  await page.keyboard.press(tab);
  await expect(reply.locator('#after-reply-code')).toBeFocused();
  await visibleCopy.click();
  await expect(body).toHaveAttribute('data-copied-test', 'visible_copy');
  await expect(visibleCopy).toHaveAttribute('aria-label', 'Copied');
});

test('Read more expands and collapses the reply while a top fenced code block keeps its visible Copy button focusable and working', async ({ page, browserName }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  const lines = Array.from({ length: 18 }, (_, i) => `const line_${i} = "${'long_code_'.repeat(16)}${i}";`).join('\n');
  const belowCode = 'below_block_'.repeat(40);
  const md = `\`\`\`ts\n${lines}\n\`\`\`\n\n[Below link](https://example.com/below)\n\n\`\`\`txt\n${belowCode}\n\`\`\`\n\n`;
  const reply = await insertReplyMarkdown(page, md, 'start');
  const body = reply.locator('.turn-card-reply-body'), more = reply.locator('.turn-card-more');
  const topBlock = body.locator('pandacode-code').first();
  const topPre = topBlock.locator('pre');
  const topCopy = topBlock.locator('button[aria-label="Copy code"]');
  const belowLink = body.locator('a[href="https://example.com/below"]');
  const belowBlock = body.locator('pandacode-code').nth(1);
  const belowCopy = belowBlock.locator('button[aria-label="Copy code"]');
  const tab = browserName === 'webkit' ? 'Alt+Tab' : 'Tab';

  await expect(more).toHaveText('Read more');
  await expect(topCopy).toBeAttached();
  await expect(belowCopy).toBeAttached();

  // Geometry: top code block starts inside the clamp and extends past its bottom; its Copy button is fully inside,
  // while the link and second code block lie below the clamp bottom.
  const clamp = (await body.boundingBox())!;
  const clampBottom = clamp.y + clamp.height;
  const topPreBox = (await topPre.boundingBox())!;
  const topCopyBox = (await topCopy.boundingBox())!;
  expect(topPreBox.y).toBeLessThan(clampBottom);
  expect(topPreBox.y + topPreBox.height).toBeGreaterThan(clampBottom);
  expect(topCopyBox.y).toBeGreaterThanOrEqual(clamp.y);
  expect(topCopyBox.y + topCopyBox.height).toBeLessThanOrEqual(clampBottom);
  expect((await belowLink.boundingBox())!.y).toBeGreaterThanOrEqual(clampBottom);
  expect((await belowBlock.boundingBox())!.y).toBeGreaterThanOrEqual(clampBottom);

  // Top code block and its visible Copy button stay non-inert; clipped controls below the clamp are inert.
  await expect(topBlock).not.toHaveAttribute('inert');
  await expect(topPre).not.toHaveAttribute('inert');
  await expect(topCopy).not.toHaveAttribute('inert');
  await expect(belowLink).toHaveAttribute('inert');
  await expect(belowBlock).toHaveAttribute('inert');

  // Keyboard Tab reaches the visible Copy button and skips both the bottom-clipped <pre> and all controls below.
  await bracketReplyCode(reply);
  // Restore the below link's natural tabbability so inertness is what keeps it out of focus order.
  await belowLink.evaluate((node: HTMLElement) => node.removeAttribute('tabindex'));
  const before = reply.locator('#before-reply-code'), after = reply.locator('#after-reply-code');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(topCopy).toBeFocused();
  await page.keyboard.press(tab);
  await expect(after).toBeFocused();

  // Attempting to focus controls below the clamp fails while collapsed.
  await belowLink.evaluate((node: HTMLElement) => node.focus());
  await belowCopy.evaluate((node: HTMLElement) => node.focus());
  await expect(after).toBeFocused();

  // Clicking the visible Copy button copies the code block's text and updates its label.
  await page.evaluate(() => {
    (window as any).__copied = '';
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText: async (text: string) => { (window as any).__copied = text; } },
    });
  });
  await topCopy.click();
  await expect(topBlock.locator('button[aria-label="Copied"]')).toBeAttached();
  expect(await page.evaluate(() => (window as any).__copied)).toContain('const line_0 =');
  expect(await page.evaluate(() => (window as any).__copied)).toContain('const line_17 =');

  // Expanding restores scrollability on the top <pre> and removes inertness from controls below the clamp.
  await more.click();
  await expect(more).toHaveText('Show less');
  await expect(topPre).toHaveAttribute('tabindex', '0');
  await expect(belowLink).not.toHaveAttribute('inert');
  await expect(belowBlock).not.toHaveAttribute('inert');
  await before.focus();
  await page.keyboard.press(tab);
  await expect(topPre).toBeFocused();

  // Collapsing again keeps the top Copy button focusable and re-applies inert below the clamp.
  await more.click();
  await expect(more).toHaveText('Read more');
  await expect(topBlock).not.toHaveAttribute('inert');
  await expect(topPre).not.toHaveAttribute('inert');
  await expect(topCopy).not.toHaveAttribute('inert');
  await expect(belowLink).toHaveAttribute('inert');
  await expect(belowBlock).toHaveAttribute('inert');
});

test('the footer opens the turn diff', async ({ page }) => {
  await open(page);
  await cards(page).nth(1).locator('.turn-card-foot-open').click();
  const review = page.locator('.change-review-dialog');
  await expect(review).toBeVisible();
  await expect(review).toContainText('search');
});

test('Show less at the end of the thread keeps the reply top still', async ({ page }) => {
  await open(page);
  // The room the reply gives up past what the scroll can lose stays as blank space, so its top holds.
  const reply = cards(page).nth(1).locator('.turn-card-reply'), more = reply.locator('.turn-card-more');
  const body = reply.locator('.turn-card-reply-body'), scroller = transcript(page);
  const waitForReply = () => expect.poll(() => body.evaluate(node =>
    node.getAnimations().length === 0 && node.style.overflow === '',
  )).toBe(true);
  // Both land after the thread opens and move the end of the thread: measured before them, the reply's place is not its last.
  await expect(body.locator('li').first()).toBeAttached();
  await expect(page.locator('#wake-strip')).toBeVisible();
  await more.click();
  await expect(more).toHaveText('Show less');
  await waitForReply();
  await scroller.evaluate(node => { node.scrollTop = node.scrollHeight; });
  await expect.poll(() => scroller.evaluate(node =>
    node.scrollHeight - node.clientHeight - node.scrollTop,
  )).toBeLessThanOrEqual(1);
  const top = (await reply.boundingBox())!.y;
  await more.click();
  await expect(more).toHaveText('Read more');
  await waitForReply();
  await expect.poll(() => scroller.locator('.transcript-tail-spacer').evaluateAll(nodes =>
    nodes.some(node => node.getAnimations().length > 0),
  )).toBe(false);
  expect(Math.abs((await reply.boundingBox())!.y - top)).toBeLessThanOrEqual(1);
});

test('code hidden under Read more is no scroller, so the fade costs WebKit no layer', async ({ page, browserName }) => {
  const wide = `\`\`\`ts\nconst wide = "${'wide '.repeat(80)}";\n\`\`\``;
  await exposePreviewMessages(page, { 'session-2': agentTurns(12, 'session-2', label => `Result ${label}\n\n${'Some text in a long reply. '.repeat(60)}\n\n${wide}`) });
  await page.goto('/');
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  const reply = page.locator('#transcript .turn-card-reply[data-overflow]').filter({ hasText: 'Result 011' }), code = reply.locator('pre');
  await expect(reply).toBeVisible({ timeout: 15_000 });
  await expect(reply.locator('pandacode-code')).toHaveAttribute('inert', '');
  await expect(code).toHaveCSS('overflow-x', 'clip');
  if (browserName === 'webkit') {
    // A scroller under the fade's mask makes WebKit back the whole clamped reply, hidden part included, with its own layer.
    // Playwright has no public layer API: this reads WebKit's inspector protocol through its internals.
    const session = (page as any)._connection.toImpl(page).delegate._session;
    await session.send('LayerTree.enable');
    const masked = async () => {
      const { root } = await session.send('DOM.getDocument', {});
      const { layers } = await session.send('LayerTree.layersForNode', { nodeId: root.nodeId });
      const reasons = await Promise.all(layers.map((layer: any) => session.send('LayerTree.reasonsForCompositingLayer', { layerId: layer.layerId }).catch(() => null)));
      return { read: layers.length > 0 && reasons.some(Boolean), masked: reasons.filter(each => each?.compositingReasons.maskWithCompositedDescendants).length };
    };
    await expect.poll(masked).toEqual({ read: true, masked: 0 });
  }
  await reply.locator('.turn-card-more').click();
  await expect(code).toHaveCSS('overflow-x', 'auto');
  await expect(code).toHaveAttribute('tabindex', '0');
  // Expanded, the code still scrolls sideways, from the keyboard and in a right-to-left reply too.
  await code.focus();
  await page.keyboard.press('ArrowRight');
  await expect.poll(() => code.evaluate(pre => pre.scrollLeft)).toBeGreaterThan(0);
  await reply.evaluate(el => el.setAttribute('dir', 'rtl'));
  await expect(code).toHaveCSS('overflow-x', 'auto');
  expect(await code.evaluate(pre => { pre.scrollLeft = 0; pre.scrollBy(-200, 0); pre.scrollBy(300, 0); return pre.scrollWidth > pre.clientWidth && pre.scrollLeft !== 0; })).toBe(true);
});

test('visible code in a clamped reply keeps its sideways place when the thread around it turns inert', async ({ page }) => {
  const wide = `const wide = "${'wide '.repeat(80)}";`;
  const fence = `\`\`\`ts\n${wide}\n\`\`\``;
  await exposePreviewMessages(page, { 'session-2': agentTurns(12, 'session-2', label => `Result ${label}\n\n${fence}\n\n${'Some text in a long reply. '.repeat(60)}\n\n${fence}`) });
  await page.goto('/');
  await page.locator('#navigation .task-item[data-id="session-2"]').click();
  const reply = page.locator('#transcript .turn-card-reply[data-overflow]').filter({ hasText: 'Result 011' });
  await expect(reply).toBeVisible({ timeout: 15_000 });
  const top = reply.locator('pre').first(), hidden = reply.locator('pre').last();
  await expect(reply.locator('pandacode-code').last()).toHaveAttribute('data-reply-inert', '');
  await expect(top).toHaveCSS('overflow-x', 'auto');
  expect(await top.evaluate(pre => { pre.scrollLeft = 120; return pre.scrollLeft; })).toBe(120);
  for (const inert of [true, false]) {
    await page.locator('#transcript').evaluate((el, inert) => { el.toggleAttribute('inert', inert); }, inert);
    await expect(top).toHaveCSS('overflow-x', 'auto');
    expect(await top.evaluate(pre => pre.scrollLeft)).toBe(120);
    await expect(hidden).toHaveCSS('overflow-x', 'clip');
  }
});

for (const host of ['Markdown', 'rich HTML'] as const) {
  for (const size of ['wide', 'short'] as const) {
    test(`Read more expands and collapses the reply after hidden ${size} ${host} code comes back above the clamp`, async ({ page }) => {
      await page.emulateMedia({ reducedMotion: 'reduce' });
      const text = size === 'wide' ? 'long_code_'.repeat(100) : 'short code';
      const prose = 'Opening the disclosure moves the code below the clamp.\n\n'.repeat(6);
      const fence = host === 'Markdown' ? `\`\`\`txt\n${text}\n\`\`\`` : `\`\`\`html\n<pre style="margin:0"><code>${text}</code></pre>\n\`\`\``;
      const reply = await insertReplyMarkdown(page, `<details>\n<summary>More context</summary>\n\n${prose}</details>\n\n${fence}\n\n`, 'start');
      const pre = reply.locator(host === 'Markdown' ? 'pandacode-code pre' : 'pandacode-rich-html pre');
      const summary = reply.locator('summary').filter({ hasText: 'More context' }), more = reply.locator('.turn-card-more');
      const hidden = () => pre.evaluate(el => {
        for (let node: Node | null = el; node; node = node.parentNode ?? (node instanceof ShadowRoot ? node.host : null)) if (node instanceof Element && node.hasAttribute('inert')) return true;
        return false;
      });
      // Only code that overflows is a Tab stop, with the name and role of a scroll region.
      const shown = async () => {
        await expect.poll(hidden).toBe(false);
        for (const [name, value] of [['tabindex', '0'], ['role', 'region'], ['aria-label', 'Code block']]) {
          if (size === 'wide') await expect(pre).toHaveAttribute(name, value); else await expect(pre).not.toHaveAttribute(name);
        }
      };
      await expect(pre).toBeAttached({ timeout: 20_000 });
      await shown();
      await summary.click();
      await expect.poll(hidden).toBe(true);
      for (let round = 0; round < 2; round++) {
        await more.click();
        await expect(more).toHaveText('Show less');
        await shown();
        await more.click();
        await expect(more).toHaveText('Read more');
        await expect.poll(hidden).toBe(true);
        await expect(pre).not.toHaveAttribute('tabindex');
      }
      if (host === 'Markdown') await expect(pre).toHaveCSS('overflow-x', 'clip');
      await summary.click();
      await shown();
      await expect(pre).toHaveCSS('overflow-x', 'auto');
      if (size === 'short') return;
      await pre.focus();
      await page.keyboard.press('ArrowRight');
      await expect.poll(() => pre.evaluate(el => el.scrollLeft)).toBeGreaterThan(0);
    });
  }
}
