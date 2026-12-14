import { expect, test } from '@playwright/test';
import { cards, liveEvent, open, step } from './helpers';

test('a live turn shows a loading state, ticks its time and freezes it at the end', async ({ page }) => {
  await page.clock.install();
  await open(page);
  await page.clock.pauseAt(await page.evaluate(() => Date.now() + 500));
  await page.locator('#prompt').fill('Explain the preview');
  await page.locator('#prompt').press('Enter');
  const live = page.locator('#stream-region .turn-card.is-live');
  await expect(live).toBeVisible();
  await expect(live.locator('.turn-card-skeleton')).toBeVisible();
  await expect(live.locator('.turn-activity-label')).not.toBeEmpty();
  await expect(live.locator('.turn-card-time[data-live]')).toBeVisible();
  // Text replaces the skeleton inside the inner card.
  for (let step = 0; step < 40 && !(await live.locator('.live-message:not([hidden])').count()); step++) { await page.clock.runFor(50); await page.waitForTimeout(16); }
  await expect(live.locator('.turn-card-reply .live-text')).not.toBeEmpty();
  await expect(live.locator('.turn-card-skeleton')).toBeHidden();
  for (let step = 0; step < 80 && await page.getByRole('button', { name: 'Stop task', exact: true }).isVisible(); step++) { await page.clock.runFor(100); await page.waitForTimeout(16); }
  await expect(page.locator('#stream-region .turn-card')).toHaveCount(0);
  const last = cards(page).last();
  await expect(last).toContainText('This is the browser preview.');
  await expect(last.locator('.turn-card-foot')).toContainText('changed files');
  // The reply the reader watched stream stays open; the time no longer ticks.
  await expect(last.locator('.turn-card-reply')).toHaveAttribute('data-open', '');
  const time = last.locator('.turn-card-time');
  await expect(time).not.toHaveAttribute('data-live', '');
  const frozen = await time.textContent();
  await page.clock.runFor(5000);
  await expect(time).toHaveText(frozen!);
});

test('short Markdown code stays out of the Tab order and overflowing Markdown code can receive focus and scroll', async ({ page }) => {
  await open(page);
  await liveEvent(page, { kind: 'text', text: '```\nshort\n```\n\n' });
  const live = page.locator('#stream-region .turn-card.is-live');
  const short = live.locator('.markdown pre');
  await expect(short).toBeVisible();
  await expect(short).not.toHaveAttribute('tabindex');
  await expect(short).not.toHaveAttribute('role');
  await expect(short).not.toHaveAttribute('aria-label');
  await live.locator('.turn-activity-summary').focus();
  await page.keyboard.press('Tab');
  await expect(short).not.toBeFocused();
});

test('overflowing Markdown code can receive focus and scroll as its layout changes', async ({ page }) => {
  await open(page);
  await liveEvent(page, { kind: 'text', text: `\`\`\`\n${'long_code_'.repeat(20)}\n${'short\n'.repeat(12)}\`\`\`\n` });
  const live = page.locator('#stream-region .turn-card.is-live');
  const code = live.locator('.markdown pre');
  await expect(code).toBeVisible();
  await code.evaluate(node => { node.style.width = '220px'; node.style.maxHeight = '70px'; });
  await expect(code).toHaveAttribute('tabindex', '0');
  await expect(code).toHaveAttribute('role', 'region');
  await expect(code).toHaveAccessibleName('Code block');
  await live.locator('.turn-activity-summary').focus();
  await page.keyboard.press('Tab');
  await expect(code).toBeFocused();
  await expect(code).toHaveCSS('outline-width', '2px');
  await expect(code).toHaveCSS('outline-style', 'solid');
  await page.keyboard.press('ArrowRight');
  await expect.poll(() => code.evaluate(node => node.scrollLeft)).toBeGreaterThan(0);
  await page.keyboard.press('ArrowDown');
  await expect.poll(() => code.evaluate(node => node.scrollTop)).toBeGreaterThan(0);
  await code.evaluate(node => { node.style.width = '2400px'; node.style.maxHeight = 'none'; });
  await expect(code).not.toHaveAttribute('tabindex');
  await expect(code).not.toHaveAttribute('role');
  await expect(code).not.toHaveAttribute('aria-label');
  await code.evaluate(node => { node.style.width = '220px'; });
  await expect(code).toHaveAttribute('tabindex', '0');
});

test('streaming code blocks throttle overflow reads and ignore 1px vertical subpixel rounding on arrow keys', async ({ page }) => {
  await open(page);
  await liveEvent(page, { kind: 'text', text: '```\nline 0\n' });
  const live = page.locator('#stream-region .turn-card.is-live');
  const code = live.locator('.markdown pre');
  await expect(code).toBeVisible();
  // Set width and let the creation/resize sync settle before instrumenting scrollWidth reads during active streaming.
  await code.evaluate(node => { node.style.width = '220px'; node.style.maxHeight = 'none'; });
  await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
  // Stream 12 deltas across consecutive animation frames in-page (avoiding Playwright IPC jitter).
  const started = await code.evaluate(async node => {
    const desc = Object.getOwnPropertyDescriptor(Element.prototype, 'scrollWidth')!;
    let reads = 0;
    Object.defineProperty(node, 'scrollWidth', {
      configurable: true,
      get() { reads++; return desc.get!.call(this); },
    });
    (node as any).__burstReads = () => reads;
    const sessionId = document.querySelector<HTMLElement>('.task-item.selected')!.dataset.id;
    const emit = (window as any).__previewEmit;
    const started = performance.now();
    for (let i = 1; i <= 12; i++) {
      emit('agent-event', { sessionId, kind: 'text', text: `${'long_code_'.repeat(18)}_${i}\n` });
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
    return started;
  });
  // Slow paints back off up to MAX_WAIT_MS (250 ms), so wait past it with a generous time-bounded poll instead of a fixed rAF count.
  await expect.poll(async () => (await code.textContent()) ?? '', { timeout: 3000, intervals: [16, 32, 50, 100] }).toContain('_12');
  const burst = await code.evaluate((node, started) => {
    const reads = (node as any).__burstReads() as number;
    delete (node as any).__burstReads;
    return { reads, elapsed: performance.now() - started };
  }, started);
  // At most ~1 throttled check per 250ms window (far below the 12+ per-frame reads an unthrottled observer did).
  expect(burst.reads).toBeLessThanOrEqual(Math.max(2, Math.ceil(burst.elapsed / 250) + 1));
  // Closing the fence triggers an immediate sync so the overflowing block becomes focusable right away.
  await liveEvent(page, { kind: 'text', text: '```\n' });
  await expect(code).toHaveAttribute('tabindex', '0');
  await expect(code).toHaveAttribute('role', 'region');
  await expect(code).toHaveAccessibleName('Code block');

  // With 1px vertical subpixel rounding on a horizontally-overflowing <pre>, ArrowDown/ArrowUp must NOT be swallowed.
  const arrowResult = await code.evaluate(node => {
    delete (node as any).scrollWidth;
    const height = node.clientHeight;
    Object.defineProperty(node, 'scrollHeight', { configurable: true, get: () => height + 1 });
    node.focus();
    const send = (key: string) => {
      const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true });
      node.dispatchEvent(event);
      return event.defaultPrevented;
    };
    try {
      return { down: send('ArrowDown'), up: send('ArrowUp'), right: send('ArrowRight') };
    } finally {
      delete (node as any).scrollHeight;
    }
  });
  expect(arrowResult).toEqual({ down: false, up: false, right: true });
});

test('overflowing thinking output can receive focus and scroll vertically by keyboard', async ({ page }) => {
  await open(page);
  await liveEvent(page, { kind: 'thinking', text: 'Thinking through another option.\n'.repeat(80) });
  const fold = page.locator('#stream-region .thinking-block');
  const summary = fold.locator('summary');
  await summary.focus();
  await page.keyboard.press('Enter');
  const output = fold.getByRole('region', { name: 'Thinking output', exact: true });
  await expect(output).toBeVisible();
  expect(await output.evaluate(node => node.scrollHeight)).toBeGreaterThan(await output.evaluate(node => node.clientHeight));
  await page.keyboard.press('Tab');
  await expect(output).toBeFocused();
  await expect(output).toHaveCSS('outline-width', '2px');
  await expect(output).toHaveCSS('outline-style', 'solid');
  await page.keyboard.press('ArrowDown');
  await expect.poll(() => output.evaluate(node => node.scrollTop)).toBeGreaterThan(0);
});

test('streaming and saved Markdown preserve escaped code without layout attributes in cached HTML', async ({ page }) => {
  await open(page);
  const results = await page.evaluate(async () => {
    const { markdownHtml, markdownNodes } = await import('/src/dom.ts');
    const source = '```html\n<img src=x onerror=alert(1)>\n```\n';
    const results = [];
    for (const value of [source, source + '\n$$\nx^2\n$$\n']) {
      const html = document.createElement('template');
      html.innerHTML = await markdownHtml(value);
      for (const template of [html, await markdownNodes(value)]) {
        const pre = template.content.querySelector('pre')!;
        results.push([pre.getAttribute('tabindex'), pre.getAttribute('role'), pre.getAttribute('aria-label'), pre.textContent?.trim()]);
      }
    }
    return results;
  });
  expect(results).toEqual(Array.from({ length: 4 }, () => [null, null, null, '<img src=x onerror=alert(1)>']));
});

for (const forcedColors of ['none', 'active'] as const) {
  test(`running trace text stays fully opaque with forced colors ${forcedColors}`, async ({ page, browserName }) => {
    test.skip(forcedColors === 'active' && browserName !== 'chromium', 'Forced colors emulation requires Chromium.');
    await page.emulateMedia({ forcedColors, reducedMotion: 'no-preference' });
    await open(page);
    const html = page.locator('html');
    await expect(html).toHaveAttribute('data-ready', '');
    await liveEvent(page, { kind: 'thinking', text: 'Considering the next step.' });
    const live = page.locator('#stream-region .turn-card.is-live');
    const label = live.locator('.turn-activity-label');
    const glyph = label.locator('.trace-glyph');
    await expect(label).toHaveAttribute('data-mode', 'status');
    await expect(html).toHaveAttribute('data-streaming', '');
    await expect(glyph).toBeVisible();
    await expect(glyph).toHaveClass(/\bis-dots\b/);
    await expect(glyph).toHaveCSS('animation-name', 'none');
    await expect(glyph).toHaveCSS('opacity', '1');
    const opacityAtPulseMidpoint = (node: Element) => {
      for (const animation of node.getAnimations()) {
        if (animation instanceof CSSAnimation && animation.animationName === 'state-pulse') {
          animation.currentTime = Number(animation.effect!.getComputedTiming().duration) / 2;
        }
      }
      return getComputedStyle(node).opacity;
    };
    expect(await label.evaluate(opacityAtPulseMidpoint)).toBe('1');
    if (forcedColors === 'active') {
      const colors = await glyph.locator('i').first().evaluate(dot => {
        const reference = document.createElement('span');
        reference.style.cssText = 'color: CanvasText; background-color: Canvas';
        document.body.append(reference);
        const result = {
          dot: getComputedStyle(dot).backgroundColor,
          foreground: getComputedStyle(reference).color,
          canvas: getComputedStyle(reference).backgroundColor,
        };
        reference.remove();
        return result;
      });
      expect(colors.dot).toBe(colors.foreground);
      expect(colors.dot).not.toBe(colors.canvas);
    } else {
      const runningColor = await glyph.evaluate(node => {
        const reference = document.createElement('span');
        reference.style.color = 'var(--ds-info)';
        node.append(reference);
        const color = getComputedStyle(reference).color;
        reference.remove();
        return color;
      });
      await expect(glyph.locator('i').first()).toHaveCSS('background-color', runningColor);
    }

    // Keep the running glyph mounted while exercising the non-streaming CSS synchronously so deferred
    // post-boot DOM updates inside .work-area (e.g. #wake-strip) cannot re-apply data-streaming mid-check.
    const nonStreamingAnimation = await glyph.evaluate(node => {
      document.documentElement.removeAttribute('data-streaming');
      try { return getComputedStyle(node).animationName; }
      finally { document.documentElement.setAttribute('data-streaming', ''); }
    });
    expect(nonStreamingAnimation).toBe(forcedColors === 'active' ? 'none' : 'state-pulse');

    await liveEvent(page, step('printing', 'running', 'Some command output'));
    const row = live.locator('details[data-tool-key$="printing"] > summary');
    await expect(row).toBeVisible();
    expect(await row.evaluate(opacityAtPulseMidpoint)).toBe('1');
  });

  test(`running tool and bot labels stay fully opaque with forced colors ${forcedColors}`, async ({ page, browserName }) => {
    test.skip(forcedColors === 'active' && browserName !== 'chromium', 'Forced colors emulation requires Chromium.');
    await page.emulateMedia({ forcedColors, reducedMotion: 'no-preference' });
    await open(page);
    await liveEvent(page, step('waiting', 'running'));
    await liveEvent(page, step('next', 'running'));
    const waiting = page.locator('#stream-region details[data-tool-key$="waiting"]');
    await waiting.locator('summary').first().click();
    const toolStatus = waiting.locator('.tc-running');
    await expect(toolStatus).toBeVisible();
    await expect(toolStatus).toHaveCSS('animation-name', 'none');
    await expect(toolStatus).toHaveCSS('opacity', '1');

    await page.goto('/?bots=sample');
    const bots = page.locator('.sidebar-bots-bar');
    if (await bots.getAttribute('aria-pressed') !== 'true') await bots.click();
    await page.getByRole('region', { name: 'Bots', exact: true }).getByRole('button', { name: /^Chat with Writer/ }).click();
    const botStatus = page.locator('#stream-region .bot-working .bot-working-label');
    await expect(botStatus).toBeVisible();
    await expect(botStatus).toHaveCSS('animation-name', 'none');
    await expect(botStatus).toHaveCSS('opacity', '1');
  });
}

test('the reply loads only until the first text, then keeps the latest text, even between steps', async ({ page }) => {
  await open(page);
  const live = page.locator('#stream-region .turn-card.is-live'), skeleton = live.locator('.turn-card-skeleton');
  const reply = live.locator('.turn-card-reply .live-text');
  await liveEvent(page, step('one', 'running'));
  await expect(skeleton).toBeVisible();
  await liveEvent(page, { kind: 'text', text: 'Reading the config first.' });
  await expect(reply).toHaveText('Reading the config first.');
  await expect(skeleton).toBeHidden();
  // A step after the text never hands the reply back to the skeleton, nor repeats the text in the trace.
  await liveEvent(page, step('one', 'completed', 'done'));
  await liveEvent(page, { kind: 'message_start' });
  await liveEvent(page, step('two', 'running'));
  await expect(live.locator('[data-tool-key$="two"]')).toBeAttached();
  await expect(reply).toHaveText('Reading the config first.');
  await expect(skeleton).toBeHidden();
  await expect(live.locator('.live-tools .activity-commentary')).toHaveCount(0);
  // Newer text takes the reply, and the earlier text joins the trace in order.
  await liveEvent(page, { kind: 'text', text: 'Now running the tests.' });
  await expect(reply).toHaveText('Now running the tests.');
  await expect(skeleton).toBeHidden();
  await expect(live.locator('.live-tools .activity-commentary')).toHaveText('Reading the config first.');
});

test('a growing live reply only ever grows, frame by frame after paint, and eases in', async ({ page }) => {
  const errors = await open(page);
  await liveEvent(page, step('grow', 'running'));
  await liveEvent(page, { kind: 'text', text: 'Initial readable reply.' });
  await expect(page.locator('#stream-region .turn-card-reply .live-text')).toHaveText('Initial readable reply.');
  await page.waitForTimeout(300);
  // Each sample is read after the frame painted (a task queued from requestAnimationFrame); two deltas are appended.
  const frames = await page.evaluate(() => new Promise<{ body: number; content: number }[]>(resolve => {
    const sessionId = document.querySelector<HTMLElement>('.task-item.selected')!.dataset.id;
    const body = document.querySelector<HTMLElement>('#stream-region .turn-card-reply-body')!;
    const more = (from: number) => '\n\n' + Array.from({ length: 6 }, (_, i) => `Additional paragraph ${from + i} with readable text.`).join('\n\n');
    const rows: { body: number; content: number }[] = [];
    const read = () => {
      rows.push({ body: body.getBoundingClientRect().height, content: body.firstElementChild!.getBoundingClientRect().height });
      if (rows.length === 3 || rows.length === 6) (window as any).__previewEmit('agent-event', { sessionId, kind: 'text', text: more(rows.length) });
      if (rows.length >= 60) { resolve(rows); return; }
      requestAnimationFrame(() => { const channel = new MessageChannel(); channel.port1.onmessage = () => { channel.port1.close(); read(); }; channel.port2.postMessage(0); });
    };
    read();
  }));
  // A step back is the body painting shorter than it just was while its content is no shorter than that (the content
  // itself may settle shorter as the streamed text becomes formatted Markdown; that is not a rewind).
  const rewinds = frames.slice(1).filter((frame, i) => frame.body < frames[i].body - 1 && frame.content >= frames[i].body - 1);
  const heights = frames.map(frame => frame.body);
  expect(rewinds, frames.map(frame => `${Math.round(frame.body)}/${Math.round(frame.content)}`).join(' ')).toEqual([]);
  const [first, last] = [heights[0], heights[heights.length - 1]];
  expect(last).toBeGreaterThan(first + 200);
  // It eases: some frame paints between the old and the new height.
  expect(heights.some(height => height > first + 1 && height < last - 1)).toBe(true);
  expect(errors).toEqual([]);
});

test('collapsing a step while the turn runs gives its height back, with no blank band under the card', async ({ page }) => {
  await open(page);
  const live = page.locator('#stream-region .turn-card.is-live');
  const output = Array.from({ length: 40 }, (_, line) => `line ${line}`).join('\n');
  await liveEvent(page, { kind: 'text', text: 'Working on it.' });
  await liveEvent(page, step('long', 'completed', output));
  const row = live.locator('details[data-tool-key$="long"]'), summary = row.locator(':scope > summary');
  await expect(summary).toBeVisible();
  const height = async () => (await live.boundingBox())!.height;
  // Closed first (a finished step may unfold by itself), then measured once it has landed.
  await expect(async () => {
    if (await row.evaluate(node => (node as HTMLDetailsElement).open)) await summary.click();
    await expect(row).not.toHaveAttribute('open', '', { timeout: 500 });
  }).toPass();
  await page.waitForTimeout(500);
  const closed = await height();
  await summary.click();
  await expect(row).toHaveAttribute('open', '');
  await expect.poll(height).toBeGreaterThan(closed + 40);
  await summary.click();
  await expect(row).not.toHaveAttribute('open', '');
  await expect.poll(height).toBeLessThan(closed + 4);
  // It holds from there: it does not spring back to the tallest height it reached.
  await page.waitForTimeout(600);
  expect(await height()).toBeLessThan(closed + 4);
});

test('the live card shrinks back as a long output folds by itself, leaving no blank band', async ({ page }) => {
  await open(page);
  const live = page.locator('#stream-region .turn-card.is-live');
  const output = Array.from({ length: 400 }, (_, line) => `output line ${line}`).join('\n');
  await liveEvent(page, { kind: 'text', text: 'Looking into it.' });
  await liveEvent(page, step('long', 'running'));
  await liveEvent(page, step('long', 'completed', output));
  const long = live.locator('details[data-tool-key$="long"]');
  await expect(long).toHaveAttribute('open', '');
  await page.waitForTimeout(500);
  const tallest = (await live.boundingBox())!.height;
  // Newer steps take its place among the open result cards, so the long one folds.
  for (const id of ['b', 'c']) {
    await liveEvent(page, step(id, 'running'));
    await page.waitForTimeout(150);
    await liveEvent(page, step(id, 'completed', 'short'));
    await page.waitForTimeout(350);
  }
  await expect(long).not.toHaveAttribute('open', '');
  await expect.poll(async () => (await live.boundingBox())!.height).toBeLessThan(tallest - 60);
  await page.waitForTimeout(400);
  // The card is exactly its content: nothing props it open.
  const { height, content } = await live.evaluate(card => {
    const last = [...card.children].filter(child => child.getClientRects().length).at(-1)!;
    return { height: card.getBoundingClientRect().bottom, content: last.getBoundingClientRect().bottom };
  });
  expect(height - content).toBeLessThan(16);
  expect(await live.evaluate(card => (card as HTMLElement).style.minHeight)).toBe('');
});

test('what sits above the live card stays still as it shrinks', async ({ page }) => {
  // Keep the preview wake-up strip from changing the viewport during the measurements.
  await page.addInitScript(() => { Object.assign(window, { __schedules: [] }); });
  await open(page);
  const live = page.locator('#stream-region .turn-card.is-live');
  const output = Array.from({ length: 400 }, (_, line) => `output line ${line}`).join('\n');
  const cardTop = () => live.evaluate(card => card.getBoundingClientRect().top);
  await liveEvent(page, { kind: 'text', text: 'Looking into it.' });
  // Pinned to the end of a thread that overflows, with the card's top in view.
  await liveEvent(page, step('long', 'completed', output));
  await page.waitForTimeout(500);
  await page.locator('#transcript').evaluate(node => { node.scrollTop = node.scrollHeight; });
  await page.waitForTimeout(100);
  const long = live.locator('details[data-tool-key$="long"]');
  await expect(long).toHaveAttribute('open', '');
  const held = await cardTop();
  expect(held).toBeGreaterThan(60);
  const before = (await live.boundingBox())!.height;
  await long.locator(':scope > summary').evaluate(node => (node as HTMLElement).click());
  await expect.poll(async () => (await live.boundingBox())!.height).toBeLessThan(before - 60);
  await page.waitForTimeout(400);
  expect(Math.abs(await cardTop() - held)).toBeLessThan(2);
});

test('a card taller than the window folds down into view, never leaving the window empty', async ({ page }) => {
  await open(page);
  await page.setViewportSize({ width: 1440, height: 620 });
  const live = page.locator('#stream-region .turn-card.is-live');
  const output = Array.from({ length: 400 }, (_, line) => `output line ${line}`).join('\n');
  await liveEvent(page, { kind: 'text', text: 'Looking into it.' });
  for (const id of ['a', 'b', 'c']) await liveEvent(page, step(id, 'completed', output));
  await page.waitForTimeout(700);
  await page.locator('#transcript').evaluate(node => { node.scrollTop = node.scrollHeight; });
  await page.waitForTimeout(100);
  expect(await live.evaluate(card => card.getBoundingClientRect().top)).toBeLessThan(0);
  await liveEvent(page, { kind: 'text', text: 'Here is the answer.' });
  await expect.poll(() => live.locator('details.turn-activity').evaluate(node => (node as HTMLElement).dataset.folded !== undefined), { timeout: 3000 }).toBe(true);
  await page.waitForTimeout(500);
  const shown = await live.evaluate(card => { const box = card.getBoundingClientRect(), view = document.querySelector('#transcript')!.getBoundingClientRect(); return { top: box.top, bottom: box.bottom, viewTop: view.top, viewBottom: view.bottom }; });
  expect(shown.top).toBeGreaterThanOrEqual(shown.viewTop);
  expect(shown.top).toBeLessThan(shown.viewBottom - 40);
});

test('the live time ticks while the turn runs', async ({ page }) => {
  await page.clock.install();
  await page.goto('/?trace');
  await page.locator('.task-item', { hasText: 'Morning brief' }).click();
  await page.locator('#prompt').fill('Give me my morning brief');
  await page.locator('#prompt').press('Enter');
  const time = page.locator('#stream-region .turn-card.is-live .turn-card-time[data-live]');
  await expect(time).toBeVisible();
  for (let step = 0; step < 50 && (await time.textContent()) !== '2s'; step++) { await page.clock.runFor(100); await page.waitForTimeout(16); }
  await expect(time).toHaveText('2s');
  expect(await time.evaluate(node => getComputedStyle(node).fontVariantNumeric)).toContain('tabular-nums');
});

test('reduced motion leaves no card animations', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await open(page);
  const animations = () => page.evaluate(() => document.getAnimations().filter(animation => {
    const target = (animation.effect as KeyframeEffect | null)?.target;
    return target instanceof Element && target.closest('.turn-card');
  }).length);
  await cards(page).nth(1).locator('.turn-card-more').click();
  await cards(page).nth(1).locator('.turn-activity-summary').click();
  expect(await animations()).toBe(0);
  await page.locator('#prompt').fill('Explain the preview');
  await page.locator('#prompt').press('Enter');
  await expect(page.locator('#stream-region .turn-card.is-live')).toBeVisible();
  expect(await animations()).toBe(0);
  await expect(page.locator('#stream-region .turn-card')).toHaveCount(0, { timeout: 8000 });
  expect(await animations()).toBe(0);
});

test('a same-turn redraw keeps the painted live reply on screen, even while the reader types', async ({ page }) => {
  const errors = await open(page);
  await liveEvent(page, step('one', 'running'));
  // The preview's own task runs too, so it takes the steer (preview.ts steer_task).
  await page.evaluate(() => (window as any).__previewSetStatus(document.querySelector<HTMLElement>('.task-item.selected')!.dataset.id, 'running'));
  const reply = Array.from({ length: 60 }, (_, i) => `## Part ${i}\n\nParagraph ${i} with **bold** words and \`code\` that keep the reply long.`).join('\n\n');
  expect(reply.length).toBeGreaterThan(4096);
  await liveEvent(page, { kind: 'text', text: reply });
  const text = page.locator('#stream-region .turn-card-reply .live-text');
  await expect(text.locator('h2').last()).toHaveText('Part 59');
  // Queue a message, then keep typing: Steer (below) redraws the whole transcript mid-turn (renderTranscript).
  const prompt = page.locator('#prompt');
  await prompt.fill('Also check the tests');
  await prompt.press('Enter');
  const steer = page.getByRole('button', { name: 'Steer now: Also check the tests' });
  await expect(steer).toBeVisible();
  await prompt.pressSequentially('Still typ');
  // Wait for the visible Markdown tail to paint, then sample through the new bubble and two more paints.
  const frames = await page.evaluate(async () => {
    const afterPaint = () => new Promise<void>(resolve => requestAnimationFrame(() => {
      const channel = new MessageChannel();
      channel.port1.onmessage = () => { channel.port1.close(); resolve(); };
      channel.port2.postMessage(0);
    }));
    await afterPaint();
    const transcript = document.querySelector<HTMLElement>('#transcript')!;
    const replySelector = '#stream-region .turn-card-reply .live-text';
    const before = transcript.querySelector(replySelector);
    const sample = () => {
      const now = transcript.querySelector(replySelector);
      const heading = now?.querySelector('h2:last-of-type');
      const paragraph = now?.querySelector('p:last-of-type');
      const viewport = transcript.getBoundingClientRect();
      const inView = (element: Element | null | undefined) => {
        const rect = element?.getBoundingClientRect();
        return Boolean(rect && rect.height > 0 && rect.top >= viewport.top && rect.bottom <= viewport.bottom);
      };
      return {
        steerAppeared: [...transcript.querySelectorAll('.user-message')].at(-1)?.textContent?.includes('Also check the tests') ?? false,
        sameReply: now !== null && now === before,
        markdown: now?.classList.contains('markdown') ?? false,
        heading: heading?.textContent,
        paragraph: paragraph?.textContent,
        bold: paragraph?.querySelector('strong')?.textContent,
        code: paragraph?.querySelector('code')?.textContent,
        tailInView: inView(heading) && inView(paragraph),
      };
    };
    const rows = [sample()];
    document.querySelector<HTMLButtonElement>('[aria-label="Steer now: Also check the tests"]')!.click();
    const deadline = performance.now() + 5000;
    let afterSteer = 0;
    do {
      await afterPaint();
      const frame = sample();
      rows.push(frame);
      afterSteer = frame.steerAppeared ? afterSteer + 1 : 0;
    } while (afterSteer < 3 && performance.now() < deadline);
    return { rows, afterSteer };
  });
  expect(frames.rows[0].steerAppeared).toBe(false);
  expect(frames.afterSteer, 'The new Steer bubble should appear and stay through two more paints').toBe(3);
  for (const [index, frame] of frames.rows.entries()) {
    expect(frame, `Paint sample ${index}`).toMatchObject({
      sameReply: true,
      markdown: true,
      heading: 'Part 59',
      paragraph: 'Paragraph 59 with bold words and code that keep the reply long.',
      bold: 'bold',
      code: 'code',
      tailInView: true,
    });
  }
  await expect(page.locator('#transcript .user-message').last()).toContainText('Also check the tests');
  await expect(prompt).toBeFocused();
  await expect(prompt).toHaveValue('Still typ');
  // The kept reply goes on streaming.
  await liveEvent(page, { kind: 'text', text: '\n\n## Part 60\n\nThe newest paragraph.' });
  await expect(text.locator('h2').last()).toHaveText('Part 60');
  await expect(text).toContainText('The newest paragraph.');
  await prompt.pressSequentially('ing');
  await expect(prompt).toHaveValue('Still typing');
  expect(errors).toEqual([]);
});
