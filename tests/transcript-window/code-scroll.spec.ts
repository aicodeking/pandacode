import { expect, test } from '@playwright/test';
import { say, setThread } from '../transcript-fixtures';
import { transcriptOf, watchErrors, openThread } from '../helpers/transcript';

test.describe('transcript window', () => {
test('streaming Markdown updates the keyboard focusability of both fences in one throttle window', async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('html')).toHaveAttribute('data-ready', '');
  await page.evaluate(async () => {
    const { markdownHtml } = await import('/src/dom.ts');
    await markdownHtml('Warm the Markdown renderer.');
  });
  const T0 = Date.parse('2026-11-08T12:00:00Z');
  await page.clock.install({ time: T0 });
  await page.clock.pauseAt(T0 + 1_000);
  const paint = (wide: boolean) => page.evaluate(async wide => {
    const { streamMarkdown } = await import('/src/streaming-markdown.ts');
    let target = document.querySelector<HTMLElement>('#streamed-fences');
    if (!target) {
      target = document.createElement('div');
      target.id = 'streamed-fences';
      target.style.width = '180px';
      document.body.append(target);
    }
    // Details keep both fences in the same open tail, even after their closing lines arrive.
    const line = wide ? 'long'.repeat(100) : 'short';
    streamMarkdown(target, `<details open><summary>Fences</summary>\n\n\`\`\`\n${line}1\n\`\`\`\n\n\`\`\`\n${line}2\n\`\`\`\n\n</details>\n`);
  }, wide);
  const pres = page.locator('#streamed-fences pre');
  await paint(false);
  await page.clock.runFor(96);
  await expect(pres).toHaveCount(2);
  expect(await pres.evaluateAll(nodes => nodes.map(node => node.getAttribute('tabindex')))).toEqual([null, null]);
  await paint(true);
  await page.clock.runFor(64);
  expect(await pres.evaluateAll(nodes => nodes.map(node => node.getAttribute('tabindex')))).toEqual([null, null]);
  await page.clock.runFor(250);
  expect(await pres.evaluateAll(nodes => nodes.map(node => node.getAttribute('tabindex')))).toEqual(['0', '0']);
});
});

test.describe('transcript window: code-scroll sync hygiene', () => {
  test('switching away from or removing code-heavy rows immediately releases detached <pre> observers', async ({ page }) => {
    const errors = watchErrors(page);
    const codeReply = (n: number) => `Turn ${n}\n\n\`\`\`ts\nconst line_${n} = "${'x'.repeat(180)}";\n\`\`\`\n`;
    const list = Array.from({ length: 12 }, (_, turn) => [
      say(turn * 2, 'user', `Code question ${turn}`),
      say(turn * 2 + 1, 'assistant', codeReply(turn)),
    ]).flat();
    await openThread(page, list);
    await expect(transcriptOf(page).locator('.markdown pre').first()).toBeVisible();

    // Wait for rAF flush to register the drawn <pre> blocks.
    await expect.poll(() => page.evaluate(async () => (await import('/src/dom.ts')).observedCodeScrollCount())).toBeGreaterThan(0);

    // Switch away to a thread without code blocks: detached <pre> observers must drop to 0 without waiting for another <pre>.
    await setThread(page, 'session-1', [say(1, 'user', 'Plain question', 'session-1'), say(2, 'assistant', 'Plain reply without code.', 'session-1')]);
    await page.locator('#navigation .task-item[data-id="session-1"]').click();
    await expect(transcriptOf(page).getByText('Plain reply without code.')).toBeVisible();
    await expect.poll(() => page.evaluate(async () => (await import('/src/dom.ts')).observedCodeScrollCount())).toBe(0);

    // Verify trimWindow / removeRows and leftRowsCache eviction also release detached <pre> nodes to 0 directly.
    const direct = await page.evaluate(async () => {
      const { observedCodeScrollCount, syncCodeScrollIn } = await import('/src/dom.ts');
      const { trimWindow } = await import('/src/transcript-window.ts');
      const { leftRowsCache } = await import('/src/transcript-view.ts');
      const host = document.body.appendChild(document.createElement('div'));
      const makeRow = (text: string) => {
        const article = host.appendChild(document.createElement('article'));
        article.className = 'markdown';
        const pre = article.appendChild(document.createElement('pre'));
        pre.style.cssText = 'width:160px;overflow:auto;white-space:pre';
        pre.textContent = text;
        syncCodeScrollIn(article);
        return { html: '', nodes: [article] };
      };
      const rowA = makeRow('long_'.repeat(60));
      const rowB = makeRow('long_'.repeat(60));
      const tail = { html: '', nodes: [host.appendChild(document.createElement('article'))] };
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      const afterMount = observedCodeScrollCount();

      // Trimming rowA releases its <pre> immediately.
      trimWindow({ sessionId: 's', first: null, ids: [['a'], ['b'], ['c']], turns: [], rows: [rowA, rowB, tail], trimmed: new Map() }, 1, () => undefined);
      const afterTrim = observedCodeScrollCount();

      // Detaching rowB and keeping/evicting it in leftRowsCache releases its <pre> immediately.
      const cache = leftRowsCache(1, 10);
      rowB.nodes[0].remove();
      cache.keep('b', { rows: [rowB], trimmed: new Map(), keys: [] });
      const afterKeepDetached = observedCodeScrollCount();
      cache.clear();
      host.remove();
      return { afterMount, afterTrim, afterKeepDetached, afterClear: observedCodeScrollCount() };
    });
    expect(direct).toEqual({ afterMount: 2, afterTrim: 1, afterKeepDetached: 0, afterClear: 0 });
    expect(errors).toEqual([]);
  });

  test('prefetching markdownHtml skips document-wide scans while inserted code blocks keep overflow-only focusability', async ({ page }) => {
    const errors = watchErrors(page);
    await page.goto('/');
    await page.locator('#navigation .task-item').first().waitFor();
    // The open thread's reply carries a code block; WebKit may still be formatting it. Its <pre> registering during the
    // prefetch below would read as the prefetch's, so the baseline waits until every transcript <pre> is observed.
    await expect(transcriptOf(page).locator('.markdown pre').first()).toBeAttached();
    await expect.poll(() => page.evaluate(async () => {
      const { isCodeScrollObserved, observedCodeScrollCount } = await import('/src/dom.ts');
      const pres = [...document.querySelectorAll('#transcript .markdown pre')];
      return pres.length > 0 && pres.every(isCodeScrollObserved) && observedCodeScrollCount() === pres.length;
    })).toBe(true);

    const result = await page.evaluate(async () => {
      const { markdown, markdownHtml, observedCodeScrollCount, pruneCodeScroll, unobserveCodeScrollIn } = await import('/src/dom.ts');
      const { streamMarkdown } = await import('/src/streaming-markdown.ts');
      const { richMarkdown } = await import('/src/rich-markdown.ts');
      const { renderBlock } = await import('/src/generative-ui-components.ts');
      const { createPullView } = await import('/src/github-pull.ts');
      const nextFrames = () => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      pruneCodeScroll();
      const baseline = observedCodeScrollCount();

      // 1. Prefetching markdownHtml must NOT trigger document.querySelectorAll('.markdown pre').
      const origQsa = document.querySelectorAll.bind(document);
      let docCodeScans = 0;
      document.querySelectorAll = ((selector: string) => {
        if (selector.includes('.markdown') && selector.includes('pre')) docCodeScans++;
        return origQsa(selector);
      }) as typeof document.querySelectorAll;
      const longMd = `\`\`\`ts\nconst overflowing = "${'a'.repeat(160)}";\n\`\`\`\n\n\`\`\`ts\nconst ok = 1;\n\`\`\``;
      try {
        await markdownHtml(longMd, false);
        await nextFrames();
      } finally {
        document.querySelectorAll = origQsa;
      }
      const afterPrefetchObserved = observedCodeScrollCount();

      // 2. Verify DOM-inserting callers all attach overflow-only keyboard focusability.
      const stage = document.body.appendChild(document.createElement('div'));
      stage.style.cssText = 'position:fixed;left:0;top:0;width:220px;visibility:visible';

      const mdHost = stage.appendChild(document.createElement('div'));
      mdHost.className = 'markdown';
      await markdown(mdHost, longMd);

      const streamHost = stage.appendChild(document.createElement('div'));
      streamMarkdown(streamHost, longMd);

      const richHost = stage.appendChild(document.createElement('div'));
      await richMarkdown(richHost, longMd, { image: async () => '' });

      const guHost = stage.appendChild(document.createElement('div'));
      const guBlock = await renderBlock('ui', JSON.stringify({ type: 'markdown', text: longMd }), '');
      guHost.append(guBlock);

      const pullHost = stage.appendChild(document.createElement('div'));
      const pull = createPullView({
        call: async () => ({
          number: 7, title: 'Code PR', body: longMd, bodyTruncated: false, state: 'open',
          url: 'https://example.com/pr/7', author: 'alice', base: 'main', head: 'feat',
          additions: 1, deletions: 0, changedFiles: 1, createdAt: new Date().toISOString(),
          updatedAt: new Date().toISOString(), mergedAt: '', mergeable: 'mergeable',
          reviewDecision: '', labels: [], checks: [], files: [], commits: [], timeline: [],
        }),
        openUrl: async () => {}, unlink: async () => {}, merged: () => {}, notify: () => {},
      });
      pull.show(pullHost, { id: 's-pr', pullRequest: { kind: 'pull', number: 7, url: 'https://example.com/pr/7', title: 'Code PR', state: 'open', checkedAt: Date.now() } } as any);

      // Wait until streaming markdown and pull view finish rendering and rAF flushes.
      for (let i = 0; i < 30; i++) {
        await nextFrames();
        if (streamHost.querySelectorAll('pre').length === 2 && pullHost.querySelectorAll('.pull-body pre').length === 2) break;
      }
      await nextFrames();

      const inspect = (root: Element) => [...root.querySelectorAll('pre')].map(pre => ({
        tabindex: pre.getAttribute('tabindex'),
        role: pre.getAttribute('role'),
        label: pre.getAttribute('aria-label'),
      }));

      const states = {
        markdown: inspect(mdHost),
        stream: inspect(streamHost),
        rich: inspect(richHost),
        generativeUi: inspect(guHost),
        pull: inspect(pullHost),
      };

      pull.dispose();
      unobserveCodeScrollIn(stage);
      stage.remove();
      const afterCleanup = observedCodeScrollCount();

      return { docCodeScans, baseline, afterPrefetchObserved, states, afterCleanup };
    });

    expect(result.docCodeScans).toBe(0);
    expect(result.afterPrefetchObserved).toBe(result.baseline);
    const expected = [
      { tabindex: '0', role: 'region', label: 'Code block' },
      { tabindex: null, role: null, label: null },
    ];
    expect(result.states.markdown).toEqual(expected);
    expect(result.states.stream).toEqual(expected);
    expect(result.states.rich).toEqual(expected);
    expect(result.states.generativeUi).toEqual(expected);
    expect(result.states.pull).toEqual(expected);
    expect(result.afterCleanup).toBe(result.baseline);
    expect(errors).toEqual([]);
  });
});
