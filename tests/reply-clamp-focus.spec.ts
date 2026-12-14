import { expect, test } from '@playwright/test';

for (const kind of ['light DOM', 'generated tabs'] as const) {
  test(`reply clamp keeps the visible link in a partially visible ${kind} panel focusable`, async ({ page, browserName }) => {
    await page.emulateMedia({ reducedMotion: 'reduce' });
    await page.goto('/');
    await expect(page.locator('#prompt')).toBeVisible();
    await page.evaluate(async kind => {
      const { replyHtml, watchReplies } = await import('/src/turn-card.ts');
      const { markdownHtml } = await import('/src/dom.ts');
      const body = '[Top link](https://example.org/top)\n\n' + 'More context.\n\n'.repeat(12) + '[Bottom link](https://example.org/bottom)';
      const tabs = { type: 'tabs', tabs: [{ label: 'Details', body }] };
      const panel = kind === 'generated tabs'
        ? await markdownHtml(['```ui', JSON.stringify(tabs), '```'].join('\n'))
        : `<div role="tabpanel" tabindex="0">${await markdownHtml(body)}</div>`;
      const host = document.createElement('section');
      host.id = 'clamp-test';
      host.style.cssText = 'position:fixed;top:40px;left:40px;width:480px;z-index:999';
      host.innerHTML = replyHtml(panel, 'clamp-test');
      document.body.append(host);
      watchReplies(host);
    }, kind);
    const host = page.locator('#clamp-test');
    const panel = host.locator('[role="tabpanel"]'), body = host.locator('.turn-card-reply-body');
    const top = panel.locator('a').first(), bottom = panel.locator('a').last();
    const more = host.getByRole('button', { name: 'Read more' });
    await expect(more).toBeVisible();
    await expect(bottom).toHaveAttribute('inert');
    const clip = (await body.boundingBox())!, first = (await top.boundingBox())!, last = (await bottom.boundingBox())!;
    expect(first.y).toBeGreaterThanOrEqual(clip.y);
    expect(first.y + first.height).toBeLessThanOrEqual(clip.y + clip.height);
    expect(last.y).toBeGreaterThanOrEqual(clip.y + clip.height);
    await expect(panel).not.toHaveAttribute('inert');
    const tab = browserName === 'webkit' ? 'Alt+Tab' : 'Tab';
    await panel.focus();
    await page.keyboard.press(tab);
    await expect(top).toBeFocused();
    await page.keyboard.press(tab);
    await expect(more).toBeFocused();

    await more.click();
    await expect(bottom).not.toHaveAttribute('inert');
    await top.focus();
    await page.keyboard.press(tab);
    await expect(bottom).toBeFocused();
  });
}

test('syncCodeScrollIn on a turn-card container and after a detached flush clears inert on expanded replies', async ({ page }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await page.goto('/');
  await expect(page.locator('#prompt')).toBeVisible();
  await page.evaluate(async () => {
    const { replyHtml, watchReplies } = await import('/src/turn-card.ts');
    const { markdownHtml, syncCodeScrollIn } = await import('/src/dom.ts');
    const body = '[Top link](https://example.org/top)\n\n' + 'More context.\n\n'.repeat(12) + '[Bottom link](https://example.org/bottom)';
    const html = await markdownHtml(body);
    const makeCard = (id: string) => {
      const card = document.createElement('article');
      card.id = id;
      card.className = 'turn-card';
      card.style.cssText = 'position:fixed;top:40px;left:40px;width:480px;z-index:999';
      card.innerHTML = replyHtml(html, id);
      document.body.append(card);
      watchReplies(card);
      return card;
    };
    (window as Window & { __clampSync?: unknown }).__clampSync = {
      cardA: makeCard('clamp-card-container'),
      cardB: makeCard('clamp-card-detached'),
      syncCodeScrollIn,
    };
  });

  const bottomA = page.locator('#clamp-card-container a').last();
  const bottomB = page.locator('#clamp-card-detached a').last();
  await expect(bottomA).toHaveAttribute('inert');
  await expect(bottomB).toHaveAttribute('inert');

  // Case 1: Expanded while detached, reattached, and synced via the outer .turn-card container (like leftRowsCache.take).
  await page.evaluate(async () => {
    const { cardA, syncCodeScrollIn } = (window as unknown as {
      __clampSync: { cardA: HTMLElement; syncCodeScrollIn: (root: ParentNode) => void };
    }).__clampSync;
    cardA.remove();
    cardA.querySelector('.turn-card-reply')!.setAttribute('data-open', '');
    document.body.append(cardA);
    syncCodeScrollIn(cardA);
  });
  await expect(bottomA).not.toHaveAttribute('inert');

  // Case 2: Expanded and synced while detached, flushed across animation frames, then reattached and flushed again.
  await page.evaluate(async () => {
    const { cardB, syncCodeScrollIn } = (window as unknown as {
      __clampSync: { cardB: HTMLElement; syncCodeScrollIn: (root: ParentNode) => void };
    }).__clampSync;
    cardB.remove();
    cardB.querySelector('.turn-card-reply')!.setAttribute('data-open', '');
    syncCodeScrollIn(cardB);
    await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
    // Still detached across the flush; now reattach and trigger a flush on an unrelated node.
    document.body.append(cardB);
    const other = document.createElement('pre');
    document.body.append(other);
    syncCodeScrollIn(other);
    other.remove();
  });
  await expect(bottomB).not.toHaveAttribute('inert');
});
