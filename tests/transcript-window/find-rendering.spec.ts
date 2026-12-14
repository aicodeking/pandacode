import { expect, test } from '@playwright/test';
import { agentTurns, say, scrollTopUntil, setThread, settled } from '../transcript-fixtures';
import { OLDEST_DRAWN, OLDEST_LOADED, transcriptOf, message, watchErrors, seed, row, openLong, openThread, noted, joinLastTurn, text } from '../helpers/transcript';

test.describe('transcript window', () => {
test('find reaches a match in a turn not drawn yet', async ({ page }) => {
  const errors = watchErrors(page);
  await openLong(page);
  await page.keyboard.press('ControlOrMeta+f');
  await page.getByRole('searchbox', { name: 'Find in thread' }).fill('Message 310');
  await expect(page.locator('.thread-find-count')).toHaveText('1 of 1');
  await expect(message(page, 310)).toBeInViewport();
  expect(errors).toEqual([]);
});

test('find formats older turns before searching them, and an empty bar draws nothing', async ({ page }) => {
  const errors = watchErrors(page);
  await openThread(page, Array.from({ length: 50 }, (_, turn) => [say(turn * 2, 'user', `Question ${turn}`), say(turn * 2 + 1, 'assistant', `The **needle${turn}** answer`)]).flat());
  await expect(transcriptOf(page).locator('strong', { hasText: /^needle49$/ })).toHaveCount(1, { timeout: 20_000 });
  await page.keyboard.press('ControlOrMeta+f');
  const find = page.getByRole('searchbox', { name: 'Find in thread' });
  await expect(find).toBeFocused();
  await page.waitForTimeout(150);
  await expect(transcriptOf(page).getByText('Question 5', { exact: true })).toHaveCount(0);
  // Spans the bold, so it only matches formatted text (raw reads `**needle5** answer`).
  await find.fill('needle5 answer');
  await expect(page.locator('.thread-find-count')).toHaveText('1 of 1');
  await expect(transcriptOf(page).locator('strong', { hasText: /^needle5$/ })).toBeInViewport();
  expect(errors).toEqual([]);
});

test('a Find bar left open draws nothing in a thread it merely arrives at', async ({ page }) => {
  const errors = watchErrors(page);
  await seed(page);
  await page.keyboard.press('ControlOrMeta+f');
  await page.getByRole('searchbox', { name: 'Find in thread' }).fill('Message');
  await row(page).click();
  await expect(message(page, 399)).toHaveCount(1);
  await page.waitForTimeout(300);
  await expect(message(page, OLDEST_DRAWN - 1)).toHaveCount(0);

  // The reader's query draws this thread; leaving and coming back, with the bar still open, does not draw it again.
  await page.getByRole('searchbox', { name: 'Find in thread' }).fill('Message 3');
  // Only down to the newest match above the window; the count still includes the ones not drawn.
  await expect(message(page, OLDEST_DRAWN - 1)).toHaveCount(1);
  await expect(page.locator('.thread-find-count')).toHaveText(/ of 100$/);
  await expect(message(page, OLDEST_LOADED)).toHaveCount(0);
  await page.locator('#navigation .task-item[data-id="session-1"]').click();
  await expect(message(page, 399)).toHaveCount(0);
  await row(page).click();
  await expect(message(page, 399)).toHaveCount(1);
  await page.waitForTimeout(300);
  await expect(message(page, OLDEST_DRAWN - 1)).toHaveCount(0);
  expect(errors).toEqual([]);
});

test('a kept account note leaves find working', async ({ page }) => {
  const errors = watchErrors(page);
  await openThread(page, noted());
  await expect(message(page, 91)).toHaveCount(1);
  await joinLastTurn(page, 93);
  await expect(message(page, 51)).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+f');
  await page.getByRole('searchbox', { name: 'Find in thread' }).fill('Message 002');
  await expect(page.locator('.thread-find-count')).toHaveText('1 of 1');
  expect(errors).toEqual([]);
});

test('find formats older replies in one pass even when they exceed the Markdown cache', async ({ page }) => {
  const errors = watchErrors(page);
  const large = 'x'.repeat(96 * 1024), olderReplies = 30;
  const list = Array.from({ length: 50 }, (_, turn) => [
    say(turn * 2, 'user', `Question ${turn}`),
    say(turn * 2 + 1, 'assistant', turn < olderReplies ? `Reply ${turn}: ${large}` : `Reply ${turn}`),
  ]).flat();
  await openThread(page, list);
  await expect(transcriptOf(page).getByText('Question 49', { exact: true })).toBeVisible();
  await settled(page);
  await expect(transcriptOf(page).getByText('Question 29', { exact: true })).toHaveCount(0);
  // Plain text is stored both as source and as HTML, so the batch exceeds the budget by over 5×.
  const limit = await page.evaluate(async () => (await import('/src/dom.ts')).markdownCache.limit);
  expect(2 * large.length * olderReplies).toBeGreaterThan(5 * limit);
  await page.keyboard.press('ControlOrMeta+f');
  const find = page.getByRole('searchbox', { name: 'Find in thread' });
  await find.evaluate(input => {
    input.addEventListener('find-refresh', () => {
      input.dataset.formatPasses = String(Number(input.dataset.formatPasses ?? 0) + 1);
    });
  });
  await find.fill('no matching reply');
  await expect(page.locator('.thread-find')).toHaveAttribute('data-counted', 'no matching reply');
  await expect(find).toHaveAttribute('data-format-passes', '1');
  await expect(page.locator('.thread-find-count')).toHaveText('No results');
  expect(errors).toEqual([]);
});

test('closing find releases rendered reply text from both counting paths', async ({ page }) => {
  await openLong(page);
  await page.keyboard.press('ControlOrMeta+f');
  const find = page.getByRole('searchbox', { name: 'Find in thread' });
  await find.fill('rendered match');
  await expect(page.locator('.thread-find')).toHaveAttribute('data-counted', 'rendered match');

  const count = async (seed: boolean) => page.evaluate(async seed => {
    const { findCounter, rememberFindRendered } = await import('/src/transcript-host.ts');
    const { markdownCache } = await import('/src/dom.ts');
    const probe = window as typeof window & { countFindReplies?: () => number[] };
    if (seed) {
      const background = { role: 'assistant', content: 'background reply' } as const;
      const cached = { role: 'assistant', content: 'cached reply' } as const;
      const evicted = { role: 'assistant', content: 'reply too large to cache' } as const;
      const html = '<p>Rendered match</p>';
      const counter = findCounter({ userHtml: () => '', version: () => 0 });
      rememberFindRendered(background.content, html);
      rememberFindRendered(evicted.content, `<p>Rendered match ${'x'.repeat(2 * 1024 * 1024)}</p>`);
      markdownCache.set(cached.content, html);
      probe.countFindReplies = () => [background, cached, evicted].map(message => counter.count(message, 'rendered match'));
      const matches = probe.countFindReplies();
      markdownCache.delete(cached.content);
      return matches;
    }
    return probe.countFindReplies!();
  }, seed);
  expect(await count(true)).toEqual([1, 1, 1]);
  await find.press('Escape');
  await expect(find).toHaveCount(0);
  expect(await count(false)).toEqual([0, 0, 0]);
});

test('find bounds the rendered reply text it keeps and skips oversized entries', async ({ page }) => {
  await page.goto('/');
  const matches = await page.evaluate(async () => {
    const { findCounter, rememberFindRendered } = await import('/src/transcript-host.ts');
    const messages = ['first', 'second', 'third', 'oversized'].map(content => ({ role: 'assistant', content } as const));
    const counter = findCounter({ userHtml: () => '', version: () => 0 });
    const count = (message: typeof messages[number]) => counter.count(message, 'rendered match');
    const remember = (index: number, chars: number) => rememberFindRendered(messages[index].content, `<p>Rendered match ${'x'.repeat(chars)}</p>`);
    const budget = 2 * 1024 * 1024;
    remember(0, budget / 3);
    remember(1, budget / 3);
    count(messages[0]); // The second entry is now least recently used.
    remember(2, budget / 3);
    remember(3, budget + 1);
    return messages.map(count);
  });
  expect(matches).toEqual([1, 0, 1, 0]);
});

test('find paints each of 18 oversized folded replies with one parse', async ({ page }) => {
  test.setTimeout(120_000);
  const errors = watchErrors(page), replyCount = 18;
  // Hold lazy paints until Find requests them, and count the Markdown engine's parsed documents by reply.
  await page.addInitScript(() => {
    const parse = JSON.parse, counts: Record<string, number> = {};
    Object.assign(window, { oversizedReplyParses: counts });
    JSON.parse = (text, reviver) => {
      const parsed = parse(text, reviver);
      if (parsed?.type === 'Document') {
        const reply = typeof text === 'string' && text.match(/Oversized reply (\d+)/)?.[1];
        if (reply) counts[reply] = (counts[reply] ?? 0) + 1;
      }
      return parsed;
    };
    window.IntersectionObserver = class extends IntersectionObserver {
      observe(target: Element): void {
        if (!target.matches('.turn-card-reply [data-markdown]')) super.observe(target);
      }
    };
  });
  // Escaped ampersands exceed the HTML cache without a large Markdown tree. Closed details keep the padding out of layout.
  const padding = '&'.repeat(174 * 1024);
  const list = Array.from({ length: replyCount }, (_, turn) => [
    say(turn * 2, 'user', `Question ${turn}`),
    say(turn * 2 + 1, 'assistant', `**Oversized reply ${turn + 1}**\n\n<details><summary>Padding</summary>\n\n${padding}\n\n</details>`),
  ]).flat();
  await openThread(page, list.slice(-4));
  const transcript = transcriptOf(page), replies = transcript.locator('.turn-card-reply:not([data-open]) [data-markdown]');
  const limit = await page.evaluate(async () => (await import('/src/dom.ts')).markdownCache.limit);
  expect(6 * padding.length).toBeGreaterThan(limit);
  await expect(replies).toHaveCount(2);
  // A mirror backfill draws the older rows in a batch so this test can focus on the subsequent Find paint.
  await setThread(page, 'mirror-long', list);
  // Move off the bottom in the same tick the backfill widens #transcript so TRIM_SETTLE_MS (400 ms) cannot trim before Find opens.
  await page.evaluate(() => {
    const scroller = document.querySelector<HTMLElement>('#transcript')!;
    const moveOffBottom = () => {
      if (scroller.scrollHeight > scroller.clientHeight + 20) scroller.scrollTop = 0;
    };
    const observer = new MutationObserver(moveOffBottom);
    observer.observe(scroller, { childList: true, subtree: true });
    (window as any).__previewEmit('mirror-messages', { sessionId: 'mirror-long', older: true });
    moveOffBottom();
    setTimeout(() => observer.disconnect(), 2000);
  });
  await expect(replies).toHaveCount(replyCount, { timeout: 30_000 });
  await expect(replies.locator('strong')).toHaveCount(0);
  const parses = () => page.evaluate(() => (window as Window & { oversizedReplyParses?: Record<string, number> }).oversizedReplyParses);
  expect(await parses()).toEqual({});
  await page.keyboard.press('ControlOrMeta+f');
  await page.getByRole('searchbox', { name: 'Find in thread' }).fill('no matching reply');
  await expect(page.locator('.thread-find')).toHaveAttribute('data-counted', 'no matching reply', { timeout: 30_000 });
  await expect(replies.locator('strong')).toHaveCount(replyCount);
  expect(await parses()).toEqual(Object.fromEntries(Array.from({ length: replyCount }, (_, index) => [index + 1, 1])));
  expect(errors).toEqual([]);
});

test('find inspects only deferred replies with the formatted source', async ({ page }) => {
  await page.goto('/');
  const result = await page.evaluate(async count => {
    const { lazyMarkdown } = await import('/src/transcript-window.ts');
    const scroller = document.body.appendChild(document.createElement('div'));
    const sources = Array.from({ length: count }, (_, index) => `Reply ${index}`);
    const painted: string[] = [];
    let inspected = 0;
    const connected = Object.getOwnPropertyDescriptor(Node.prototype, 'isConnected')!.get!;
    const lazy = lazyMarkdown(scroller, target => painted.push(target.textContent!));
    for (const source of sources) {
      const reply = scroller.appendChild(document.createElement('div'));
      reply.textContent = source;
      Object.defineProperty(reply, 'isConnected', { get() { inspected++; return connected.call(reply); } });
      lazy.defer(reply, () => {}, source);
    }
    const duplicate = scroller.appendChild(document.createElement('div'));
    duplicate.textContent = 'Another reply with the last source';
    lazy.defer(duplicate, () => {}, 'Old source');
    lazy.defer(duplicate, () => {}, sources.at(-1)!);
    lazy.flushSource('Old source');
    const before = painted.length;
    for (const source of sources) lazy.flushSource(source);
    const firstPass = inspected;
    for (const source of sources) lazy.flushSource(source);
    return { before, painted, firstPass, secondPass: inspected - firstPass };
  }, 500);
  expect(result).toEqual({
    before: 0, firstPass: 500, secondPass: 0,
    painted: [...Array.from({ length: 500 }, (_, index) => `Reply ${index}`), 'Another reply with the last source'],
  });
});

test('find counts rendered matches in older folded replies after Markdown cache eviction', async ({ page }) => {
  const errors = watchErrors(page);
  const padding = 'padding '.repeat(36 * 1024);
  const replies = [
    `**zebra** crossing C#\n\n${padding}`,
    `[x][ref] crossing\n\n${padding.repeat(2)}\n\n[ref]: https://example.com/`,
    `Another long reply\n\n${padding}`,
  ];
  const list = Array.from({ length: 50 }, (_, turn) => [
    say(turn * 2, 'user', `Question ${turn}`),
    say(turn * 2 + 1, 'assistant', replies[turn] ?? (turn === 49 ? 'zebra crossing C# and x crossing' : `Reply ${turn}`)),
  ]).flat();
  await openThread(page, list);
  const transcript = transcriptOf(page), bar = page.locator('.thread-find'), count = page.locator('.thread-find-count');
  await expect(transcript.getByText('Question 49', { exact: true })).toBeVisible();
  await settled(page);
  await expect(transcript.getByText('Question 20', { exact: true })).toHaveCount(0);
  // Source and HTML both count. The first and last replies displace each other, and the reference reply is too large.
  const limit = await page.evaluate(async () => (await import('/src/dom.ts')).markdownCache.limit);
  expect(4 * padding.length).toBeGreaterThan(limit);
  await page.keyboard.press('ControlOrMeta+f');
  const find = page.getByRole('searchbox', { name: 'Find in thread' });
  await find.evaluate(input => input.addEventListener('find-refresh', () => {
    input.dataset.formatPasses = String(Number(input.dataset.formatPasses ?? 0) + 1);
  }));
  // Wait for the single background formatting pass without drawing the old replies.
  await find.fill('no matching reply');
  await expect(bar).toHaveAttribute('data-counted', 'no matching reply');
  await expect(find).toHaveAttribute('data-format-passes', '1');
  expect(await page.evaluate(async sources => {
    const { markdownCache } = await import('/src/dom.ts');
    return sources.map(source => markdownCache.get(source) === undefined);
  }, replies)).toEqual([true, true, false]);
  for (const [query, turn] of [['x crossing', 1], ['zebra crossing C#', 0]] as const) {
    await expect(transcript.getByText(`Question ${turn}`, { exact: true })).toHaveCount(0);
    await find.fill(query);
    await expect(transcript.getByText(`Question ${turn}`, { exact: true })).toHaveCount(1);
    await expect(bar).toHaveAttribute('data-counted', query);
    await expect(count).toHaveText(/ of 2$/);
  }
  expect(errors).toEqual([]);
});

test('find counts turns not drawn yet as it finds them once drawn: punctuation, blocks and entities', async ({ page }) => {
  const errors = watchErrors(page);
  // Forty turns, all in the first page; the special replies sit in the oldest, which the window does not draw.
  const replies: Record<number, string> = { 1: 'Use C# here.', 2: 'Set `a_b` now.', 3: '# Title\n\nPara text', 0: 'Tom &amp; Jerry, cicada cocoa' };
  const list = Array.from({ length: 40 }, (_, turn) => [say(turn * 2, 'user', `Question ${turn}`), say(turn * 2 + 1, 'assistant', replies[turn] ?? `Cicada cocoa cache ${turn}`)]).flat();
  await openThread(page, list);
  await expect(transcriptOf(page).getByText('Question 39', { exact: true })).toHaveCount(1);
  await expect(transcriptOf(page).getByText('Question 1', { exact: true })).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+f');
  const find = page.getByRole('searchbox', { name: 'Find in thread' }), count = page.locator('.thread-find-count');
  // Newest first, so each is counted in memory before its turn draws.
  // A heading and the paragraph after it are two blocks: no match spans them, drawn or not.
  await find.fill('title para');
  await expect(count).toHaveText('No results');
  await find.press('Enter');
  await page.waitForTimeout(300);
  await expect(count).toHaveText('No results');
  await expect(transcriptOf(page).getByText('Question 3', { exact: true })).toHaveCount(0);
  // Markdown punctuation in the query is compared as written (C# is not every c, a_b not ab).
  for (const [query, turn] of [['para text', 3], ['a_b', 2], ['C#', 1]] as const) {
    await find.fill(query);
    await find.fill(query);
    await expect(count, query).toHaveText('1 of 1');
    await expect(transcriptOf(page).getByText(`Question ${turn}`, { exact: true })).toHaveCount(1);
  }
  // An entity reads as the page draws it: the count for the oldest turn, not drawn yet, is the one it has once drawn.
  await find.fill('tom & jerry');
  // Counted by the formatted text once every reply is formatted (by the search, formatForFind, or a step drawing it):
  // wait for that, not for a time, then search afresh, since the bar counts when it searches.
  const sources = list.filter(item => item.role === 'assistant').map(item => item.content);
  await expect.poll(() => page.evaluate(async all => {
    const { markdownCache } = await import(/* @vite-ignore */ `${location.origin}/src/dom.ts`);
    return all.every(source => markdownCache.get(source) !== undefined);
  }, sources)).toBe(true);
  await find.fill('');
  await expect(count).toHaveText('');
  await find.fill('tom & jerry');
  await expect(count).not.toHaveText('');
  const counted = await count.textContent();
  await scrollTopUntil(page, '#transcript', 'Question 0');
  await find.fill('');
  await find.fill('tom & jerry');
  await expect(count).toHaveText(counted!);
  expect(errors).toEqual([]);
});

test('a folded tool draws its body only when opened, and find still opens the fold around a match', async ({ page }) => {
  const errors = watchErrors(page);
  await openThread(page, agentTurns(16));
  await expect(text(page, 'Result 015')).toHaveCount(1);
  const card = transcriptOf(page).locator('.turn-card').filter({ hasText: 'Result 015' });
  await expect(card.locator('[data-tool-body]')).toHaveCount(3);
  await expect(card.locator('.tool-activity-body pre')).toHaveCount(0);

  // Narration inside a closed fold is still there to be found.
  await page.keyboard.press('ControlOrMeta+f');
  await page.getByRole('searchbox', { name: 'Find in thread' }).fill('Looking at part 015');
  await expect(page.locator('.thread-find-count')).toHaveText('1 of 1');
  await expect(card.locator('details.turn-activity')).toHaveAttribute('open', '');
  await page.getByRole('searchbox', { name: 'Find in thread' }).press('Escape');

  await card.locator('.tool-group-summary').first().click();
  await card.locator('details.tool-trace > summary').first().click();
  await expect(card.locator('details.tool-trace').first().locator('.tool-activity-body')).toContainText('contents');
  await expect(card.locator('[data-tool-body]')).toHaveCount(2);
  expect(errors).toEqual([]);
});

test('find reaches text inside a closed tool in a turn not drawn yet, and steps back to matches above the window', async ({ page }) => {
  const errors = watchErrors(page);
  // Sixteen turns: all in the first page (Find searches what is loaded), about six drawn.
  const list = agentTurns(16);
  list[2 * 6 + 3] = say(2 * 6 + 3, 'tool', JSON.stringify({ type: 'tool_activity', version: 1, id: 'needle', name: 'Read', status: 'completed', input: 'src/deep.ts', output: 'the hidden needle line' }));
  await openThread(page, list);
  await expect(text(page, 'Result 015')).toHaveCount(1);
  await expect(text(page, 'Result 002')).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+f');
  const find = page.getByRole('searchbox', { name: 'Find in thread' });
  await find.fill('hidden needle');
  await expect(page.locator('.thread-find')).toHaveAttribute('data-counted', 'hidden needle');
  // The tool's body shows the line twice (its file preview and the raw record): counted in memory as it draws, so the
  // count reads the same before the turn is drawn and after.
  await expect(page.locator('.thread-find-count')).toHaveText('2 of 2');
  await expect(transcriptOf(page).locator('.tool-activity-body', { hasText: 'the hidden needle line' })).toBeInViewport();
  await expect(page.locator('.thread-find-count')).toHaveText('2 of 2');
  await expect(text(page, 'Result 002')).toHaveCount(1);

  // Stepping back past the oldest drawn match draws down to the next one above it (the reader nearing the top may
  // already have drawn it), and the count holds every match, drawn or not.
  await find.fill('Result 0');
  await expect(page.locator('.thread-find')).toHaveAttribute('data-counted', 'Result 0');
  await expect(page.locator('.thread-find-count')).toHaveText(/ of 16$/);
  const label = (await page.locator('.thread-find-count').textContent())!;
  for (let at = Number(label.split(' ')[0]); at > 2; at--) await find.press('Shift+Enter');
  await expect(page.locator('.thread-find-count')).toHaveText('2 of 16');
  await find.press('Shift+Enter');
  await expect(page.locator('.thread-find-count')).toHaveText('1 of 16');
  await expect(text(page, 'Result 000')).toBeInViewport();
  expect(errors).toEqual([]);
});

test('find formats a long folded reply drawn far from the reader before searching it', async ({ page }) => {
  const errors = watchErrors(page);
  // Six tall turns: with the reply's turn they weigh under OPEN_BUDGET (20), so it opens drawn, far above the reader.
  const tall = (turn: number) => `Question ${turn}\n\n${Array.from({ length: 70 }, (_, line) => `line ${line}`).join('\n\n')}`;
  const long = `${'Context above the match.\n\n'.repeat(12)}The **zebra** crossing, see [the docs](https://example.com).\n\n${'Filler words here. '.repeat(600)}`;
  await openThread(page, [say(0, 'user', 'Start'), say(1, 'assistant', long), ...Array.from({ length: 6 }, (_, turn) => [say(2 + turn * 2, 'user', tall(turn)), say(3 + turn * 2, 'assistant', `Reply ${turn}`)]).flat()]);
  await expect(text(page, 'Reply 5')).toBeVisible();
  // Drawn, but far above the reader: left to format as it nears them, it still shows its Markdown source.
  const card = transcriptOf(page).locator('.turn-card-reply').filter({ hasText: 'zebra' });
  const reply = card.locator('.markdown');
  await expect(reply).toContainText('**zebra**');
  await expect(card).not.toHaveAttribute('data-open');
  await expect.poll(() => card.evaluate(node => node.closest<HTMLElement>('.turn-card')?.style.contentVisibility)).toBe('auto');
  await page.keyboard.press('ControlOrMeta+f');
  const find = page.getByRole('searchbox', { name: 'Find in thread' });
  // Spans the bold, so it matches only once the reply is formatted.
  await find.fill('zebra crossing');
  await expect(page.locator('.thread-find')).toHaveAttribute('data-counted', 'zebra crossing');
  await expect(page.locator('.thread-find-count')).toHaveText('1 of 1');
  const match = reply.locator('p', { has: page.locator('strong', { hasText: /^zebra$/ }) });
  await expect(card).toHaveAttribute('data-open', '');
  await expect(match).toBeVisible();
  await expect(match).toBeInViewport({ ratio: 1 });
  await expect(find).toBeFocused();
  await find.fill('](');
  await expect(page.locator('.thread-find-count')).toHaveText('No results');
  expect(errors).toEqual([]);
});

test('find counts only what the page draws: an attached file and a tool name draw no turns and find nothing', async ({ page }) => {
  test.setTimeout(120_000);
  const errors = watchErrors(page);
  const list = agentTurns(16);
  list[2 * 6] = say(2 * 6, 'user', 'Prompt 002\n\nFile context: src/notes.txt\n```\nthe zebracorn line\n```');
  list[2 * 6 + 3] = say(2 * 6 + 3, 'tool', JSON.stringify({ type: 'tool_activity', version: 1, id: 'named', name: 'Frobnicator', status: 'completed', input: 'src/a.ts', output: '' }));
  await openThread(page, list);
  await expect(text(page, 'Result 015')).toHaveCount(1);
  await settled(page);
  await expect(text(page, 'Result 002')).toHaveCount(0);
  await page.keyboard.press('ControlOrMeta+f');
  const find = page.getByRole('searchbox', { name: 'Find in thread' });
  const bar = page.locator('.thread-find'), count = page.locator('.thread-find-count');
  for (const word of ['zebracorn', 'Frobnicator']) {
    await find.fill(word);
    await expect(bar).toHaveAttribute('data-counted', word, { timeout: 20_000 });
    await expect(count).toHaveText('No results');
    await find.press('Enter');
    await page.waitForTimeout(300);
    await expect(count).toHaveText('No results');
    await expect(text(page, 'Result 002')).toHaveCount(0);
  }
  // What the user typed is still found, and draws its turn.
  await find.fill('Prompt 002');
  await expect(bar).toHaveAttribute('data-counted', 'Prompt 002', { timeout: 20_000 });
  await expect(count).toHaveText('1 of 1');
  await expect(text(page, 'Result 002')).toHaveCount(1, { timeout: 20_000 });
  expect(errors).toEqual([]);
});
});
