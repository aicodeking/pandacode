import { expect, test, type Page } from '@playwright/test';

/** Renders Markdown through the app's own pipeline (Enriched Markdown → sanitizer → KaTeX). */
async function render(page: Page, markdown: string): Promise<void> {
  await page.evaluate(async source => {
    const { markdownHtml } = await import('/src/dom.ts');
    let host = document.querySelector<HTMLElement>('#markdown-probe');
    if (!host) {
      host = document.createElement('div');
      host.id = 'markdown-probe';
      host.className = 'markdown';
      host.style.cssText = 'position:fixed;inset:40px auto auto 40px;width:640px;max-height:90vh;overflow:auto;z-index:999;padding:20px;background:var(--bg);border-radius:12px;box-shadow:0 10px 40px rgb(0 0 0 / .3)';
      document.body.append(host);
    }
    host.innerHTML = await markdownHtml(source);
  }, markdown);
}
const probe = (page: Page) => page.locator('#markdown-probe');

test.beforeEach(async ({ page }) => {
  await page.goto('/');
  await expect(page.locator('.workspace')).toBeVisible({ timeout: 15_000 });
});

test('finds text in the thread and keeps Find open during IME Escape', async ({ page }) => {
  await expect(page.locator('#transcript .user-message').first()).toBeVisible();
  await page.keyboard.press('ControlOrMeta+f');
  const input = page.getByRole('searchbox', { name: 'Find in thread', exact: true });
  await expect(input).toBeFocused();
  for (const ime of [{ isComposing: true }, { keyCode: 229 }]) {
    await input.dispatchEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true, ...ime });
    await expect(input).toBeFocused();
  }
  await input.press('Escape');
  await expect(input).toHaveCount(0);
});

test.describe('enriched markdown', () => {
  test('transcript headings keep the same relative hierarchy with and without a trace', async ({ page }) => {
    await render(page, Array.from({ length: 6 }, (_, index) => `${'#'.repeat(index + 1)} Heading ${index + 1}`).join('\n\n'));
    await probe(page).evaluate(el => {
      const message = document.createElement('article');
      message.className = 'agent-message';
      el.before(message);
      message.append(el);
      el.classList.add('message-content');
    });
    for (const traced of [false, true]) {
      await probe(page).evaluate((el, value) => el.parentElement!.classList.toggle('after-trace', value), traced);
      for (let level = 1; level <= 6; level++) {
        const heading = probe(page).getByRole('heading', { level });
        const size = level <= 2 ? 19.04 : 16;
        const style = await heading.evaluate(el => {
          const cs = getComputedStyle(el);
          return [parseFloat(cs.fontSize), parseFloat(cs.lineHeight)];
        });
        expect(style[0]).toBeCloseTo(size, 2);
        expect(style[1]).toBeCloseTo(size * 1.25, 2);
        await expect(heading).toHaveCSS('font-weight', '600');
        await expect(heading).toHaveCSS('letter-spacing', 'normal');
        await expect(heading).toHaveCSS('margin-bottom', traced ? '8px' : level === 6 ? '0px' : '10px');
      }
    }
  });

  for (const fallback of [false, true]) test(`Arabic and English prose blocks keep independent direction${fallback ? ' in fallback Markdown' : ''}`, async ({ page }) => {
    if (fallback) {
      await page.route('**/src/vendor/enriched-markdown/md4c.js*', route => route.fulfill({ contentType: 'text/javascript', body: 'export default async () => { window.__fallbackUsed = true; throw new Error("No WebAssembly"); };' }));
      await page.reload();
      await expect(page.locator('.workspace')).toBeVisible({ timeout: 15_000 });
    }
    const source = '## النتيجة!\n\nمرحبا بالعالم!\n\nHello, world!\n\n`npm test` مرحبا!\n\n- عنصر عربي!\n- English item!\n  - عنصر متداخل!\n\n1. خطوة!\n2. Next!\n\n- فقرة عربية!\n\n  Another paragraph!\n\n| الاسم | Name |\n| --- | --- |\n| أحمد! | Alice! |\n\n```js\nconst label = "مرحبا!";\n```';
    await render(page, source);
    if (fallback) expect(await page.evaluate(() => (window as any).__fallbackUsed)).toBe(true);
    const root = probe(page);
    await expect(root.locator('h2')).toHaveCSS('direction', 'rtl');
    await expect(root.locator(':scope > p').nth(0)).toHaveCSS('direction', 'rtl');
    await expect(root.locator(':scope > p').nth(1)).toHaveCSS('direction', 'ltr');
    await expect(root.locator(':scope > p').nth(2)).toHaveCSS('direction', 'rtl');
    for (const [text, direction] of [['عنصر عربي!', 'rtl'], ['English item!', 'ltr'], ['عنصر متداخل!', 'rtl'], ['خطوة!', 'rtl'], ['Next!', 'ltr'], ['فقرة عربية!', 'rtl']] as const) {
      await expect(root.locator('li').filter({ hasText: new RegExp(`^${text}`) }).last()).toHaveCSS('direction', direction);
    }
    await expect(root.locator('li p').filter({ hasText: 'Another paragraph!' })).toHaveCSS('direction', 'ltr');
    for (const tag of ['th', 'td']) {
      await expect(root.locator(tag).nth(0)).toHaveCSS('direction', 'rtl');
      await expect(root.locator(tag).nth(0)).toHaveCSS('text-align', 'start');
      await expect(root.locator(tag).nth(1)).toHaveCSS('direction', 'ltr');
    }
    await render(page, '| يسار | وسط | يمين |\n| :--- | :---: | ---: |\n| عربي | عربي | عربي |');
    for (const tag of ['th', 'td']) for (const [index, align] of ['left', 'center', 'right'].entries()) await expect(root.locator(tag).nth(index)).toHaveCSS('text-align', align);
    await render(page, source);
    await expect(root.locator('pre, code').first()).toHaveCSS('direction', 'ltr');
    expect(await root.locator('pre code').textContent()).toBe('const label = "مرحبا!";\n');
    const punctuation = await root.locator(':scope > p').evaluateAll(nodes => nodes.slice(0, 2).map(node => {
      const text = node.firstChild!;
      const rect = (at: number) => { const range = document.createRange(); range.setStart(text, at); range.setEnd(text, at + 1); return range.getBoundingClientRect().x; };
      return rect(text.textContent!.length - 1) < rect(0);
    }));
    expect(punctuation).toEqual([true, false]);
    expect(await page.evaluate(async value => {
      const { markdownHtml, markdownNodes } = await import('/src/dom.ts');
      const template = document.createElement('template'); template.innerHTML = await markdownHtml(value, false);
      return (await markdownNodes(value)).innerHTML === template.innerHTML;
    }, source)).toBe(true);
    await expect(page.locator('body')).toHaveCSS('direction', 'ltr');
    await expect(page.locator('.message-meta').first()).toHaveCSS('direction', 'ltr');
    await page.screenshot({ path: test.info().outputPath(`arabic-${fallback ? 'fallback' : 'primary'}.png`) });
  });

  test('Arabic prose isolates inline code and math without changing source content', async ({ page }) => {
    await render(page, '`npm test` $x+1$ مرحبا!\n\n$$x+1$$\n\nمرحبا <img src=x onerror="window.__owned = 1">!');
    const root = probe(page);
    await expect(root.locator('p').first()).toHaveCSS('direction', 'rtl');
    for (const selector of ['p > code', '.katex', '.md-math-block']) {
      for (const node of await root.locator(selector).all()) {
        await expect(node).toHaveCSS('direction', 'ltr');
        await expect(node).toHaveCSS('unicode-bidi', 'isolate');
      }
    }
    await expect(root.locator('p > code')).toHaveText('npm test');
    await expect(root.locator('annotation')).toHaveText(['x+1', 'x+1']);
    await expect(root.locator('img, script, [onerror]')).toHaveCount(0);
    expect(await page.evaluate(() => (window as any).__owned)).toBeUndefined();
  });

  test('renders CommonMark and GitHub extensions', async ({ page }) => {
    await render(page, '# Title\n\nSome **bold**, *em*, `code` and ~~gone~~ with a [link](https://example.com "Example").\n\n3. three\n4. four\n\n- tight\n- list\n\n> quoted\n\n---\n\n```ts\nconst x = 1 < 2;\n```');
    await expect(probe(page).locator('h1')).toHaveText('Title');
    await expect(probe(page).locator('strong')).toHaveText('bold');
    await expect(probe(page).locator('em')).toHaveText('em');
    await expect(probe(page).locator('p > code')).toHaveText('code');
    await expect(probe(page).locator('del')).toHaveText('gone');
    // The engine keeps link targets but not their optional titles.
    await expect(probe(page).locator('a[href="https://example.com"]')).toHaveText('link');
    await expect(probe(page).locator('ol')).toHaveAttribute('start', '3');
    await expect(probe(page).locator('ul > li').first()).toHaveText('tight');
    await expect(probe(page).locator('ul > li > p')).toHaveCount(0);
    await expect(probe(page).locator('blockquote')).toContainText('quoted');
    await expect(probe(page).locator('hr')).toHaveCount(1);
    await expect(probe(page).locator('pre > code.language-ts')).toHaveText('const x = 1 < 2;\n');
  });

  test('shows task lists, admonitions and aligned tables', async ({ page }) => {
    await render(page, '- [x] shipped\n- [ ] next\n\n> [!WARNING]\n> Back up first.\n\n> [!TIP]\n> Use the queue.\n\n| Left | Middle | Right |\n|:-----|:------:|------:|\n| a | b | c |');
    await expect(probe(page).locator('ul.md-task-list > li')).toHaveCount(2);
    await expect(probe(page).locator('li.md-task-done')).toHaveText('shipped');
    await expect(probe(page).getByRole('img', { name: 'Done', exact: true })).toHaveCount(1);
    await expect(probe(page).getByRole('img', { name: 'Not done', exact: true })).toHaveCount(1);
    const warning = probe(page).locator('aside.md-admonition-warning');
    await expect(warning).toHaveAttribute('role', 'note');
    await expect(warning.locator('.md-admonition-title')).toHaveText('Warning');
    await expect(warning).toContainText('Back up first.');
    await expect(probe(page).locator('aside.md-admonition-tip')).toContainText('Use the queue.');
    await expect(probe(page).locator('th.md-align-center')).toHaveText('Middle');
    await expect(probe(page).locator('td.md-align-right')).toHaveText('c');
    await expect(probe(page).locator('td').first()).toHaveClass('md-align-left');
    for (const header of await probe(page).getByRole('columnheader').all()) {
      const metrics = await header.evaluate(el => {
        const cs = getComputedStyle(el);
        return { size: parseFloat(cs.fontSize), leading: parseFloat(cs.lineHeight) };
      });
      expect(metrics.size).toBeCloseTo(11, 1);
      await expect(header).toHaveCSS('font-weight', '500');
      expect(metrics.leading).toBeCloseTo(14.3, 1);
    }
    await expect(probe(page).locator('th.md-align-center')).toHaveCSS('text-align', 'center');
    await expect(probe(page).locator('th.md-align-right')).toHaveCSS('text-align', 'right');
    const cellSize = await probe(page).locator('td').first().evaluate(el => parseFloat(getComputedStyle(el).fontSize));
    expect(cellSize).toBeCloseTo(16, 1);
    await expect(probe(page).locator('td').first()).toHaveCSS('font-weight', '400');

  });

  test('typesets inline and display math, but leaves prices alone', async ({ page }) => {
    await render(page, 'Energy is $E=mc^2$, which costs $5 and $10.\n\n$$\\int_0^1 x\\,dx = \\tfrac{1}{2}$$');
    await expect(probe(page).locator('p .katex')).toHaveCount(1);
    const katexSize = await probe(page).locator('p .katex').evaluate(el => parseFloat(getComputedStyle(el).fontSize));
    expect(katexSize).toBeCloseTo(16.8, 1);
    await expect(probe(page).locator('p .katex-mathml annotation')).toHaveText('E=mc^2');
    await expect(probe(page).locator('p')).toContainText('costs $5 and $10.');
    await expect(probe(page).locator('.md-math-block .katex-display')).toHaveCount(1);
    await expect(probe(page).locator('.md-math-block annotation')).toHaveText('\\int_0^1 x\\,dx = \\tfrac{1}{2}');
    await page.screenshot({ path: test.info().outputPath('math.png') });
  });

  test('never turns agent text into markup, scripts or loaded media', async ({ page }) => {
    await render(page, 'a <script>window.__owned = 1</script> b\n\n<img src=x onerror="window.__owned = 2">\n\n[click](javascript:window.__owned=3) ![photo](https://example.com/p.png)\n\n$\\href{javascript:alert(1)}{x}$ and $\\htmlStyle{color:red}{y}$');
    expect(await page.evaluate(() => (window as any).__owned)).toBeUndefined();
    await expect(probe(page).locator('script, img, iframe, [onerror], [style*="color:red"]')).toHaveCount(0);
    await expect(probe(page)).toContainText('<script>window.__owned = 1</script>');
    await expect(probe(page).locator('a[href^="javascript"]')).toHaveCount(0);
    await expect(probe(page).locator('a.md-media')).toHaveAttribute('href', 'https://example.com/p.png');
    await expect(probe(page).locator('a.md-media')).toHaveText('photo');
    await expect(probe(page).locator('.katex a')).toHaveCount(0);
  });

  test('chips only real cited links, and a streaming link shows its label at once with no URL syntax', async ({ page }) => {
    await render(page, 'See [notes](https://granola.ai/notes/1), [slack](slack), [https://github.com/a/b](https://github.com/a/b) and [mail](mailto:jane@example.com).');
    await expect(probe(page).locator('a.md-cite')).toHaveCount(1);
    await expect(probe(page).locator('a.md-cite')).toHaveText('notes');
    await expect(probe(page).locator('a.md-cite .brand-icon')).toHaveCount(1);
    await expect(probe(page).locator('a[href="mailto:jane@example.com"]')).not.toHaveClass(/md-cite/);
    const shown = await page.evaluate(async () => {
      const { streamMarkdown, settledMarkdown } = await import('/src/streaming-markdown.ts');
      const host = document.createElement('div'); document.body.append(host);
      const frames: string[] = [];
      for (const value of ['Kickoff [no', 'Kickoff [notes](https://gran', 'Kickoff [notes](https://granola.ai/n)']) {
        streamMarkdown(host, value);
        await new Promise(resolve => setTimeout(resolve, 120));
        frames.push((host.textContent ?? '').trim());
      }
      return { frames, settled: [settledMarkdown('a [x](http'), settledMarkdown('a [x]('), settledMarkdown('- [ ] task'), settledMarkdown('- [x'), settledMarkdown('[x](y) done'), settledMarkdown('run `npm'), settledMarkdown('```\nlist[0'), settledMarkdown('see ![chart](ht')] };
    });
    // Never held back: an open link already reads as its label.
    expect(shown.frames[0]).toBe('Kickoff no');
    expect(shown.frames[1]).toBe('Kickoff notes');
    expect(shown.frames[2]).toContain('notes');
    expect(shown.frames[2]).not.toContain('](');
    const open = '(#pandacode-open-link)';
    expect(shown.settled).toEqual([`a [x]${open}`, `a [x]${open}`, '- [ ] task', '- [x', '[x](y) done', 'run `npm`', '```\nlist[0', 'see ']);
  });

  test('keeps local file links as workspace paths', async ({ page }) => {
    await render(page, 'See [main](file:///Users/you/Projects/orbit/src/main.ts) and [a](src/a.ts).');
    await expect(probe(page).locator('a').first()).toHaveAttribute('href', '/Users/you/Projects/orbit/src/main.ts');
    await expect(probe(page).locator('a').nth(1)).toHaveAttribute('href', 'src/a.ts');
  });

  test('the parser runs under the app CSP, which needs wasm-unsafe-eval', async ({ page }) => {
    const probeCsp = async (scriptSrc: string) => {
      await page.route('**/csp-probe.html', route => route.fulfill({
        contentType: 'text/html',
        headers: { 'Content-Security-Policy': `default-src 'self'; ${scriptSrc}; style-src 'self' 'unsafe-inline'` },
        body: '<!doctype html><script type="module" src="/csp-probe.js"></script>',
      }));
      await page.route('**/csp-probe.js', route => route.fulfill({ contentType: 'text/javascript', body: `
        import create from '/src/vendor/enriched-markdown/md4c.js';
        create().then(w => { document.title = JSON.parse(w.cwrap('parseMarkdown', 'string', ['string','number','number','number','number','number','number','number','number'])('**ok**',0,1,0,0,0,0,0,1)).children[0].children[0].type; })
          .catch(() => { document.title = 'blocked'; });` }));
      await page.goto('/csp-probe.html');
      await expect(page).not.toHaveTitle('');
      return page.title();
    };
    expect(await probeCsp("script-src 'self'")).toBe('blocked');
    await page.unrouteAll();
    expect(await probeCsp("script-src 'self' 'wasm-unsafe-eval'")).toBe('Strong');
  });
});

// A reply with a table, lists, math and a long code fence: the fence is one giant block, which the
// painter renders line by line instead of re-parsing it every frame.
const FENCE = Array.from({ length: 300 }, (_, i) => `export const value${i} = compute(${i}) < limit && flag; // line ${i}`).join('\n');
const REPLY = `## Result\n\n| File | Change |\n| --- | ---: |\n| alpha | 1 |\n| beta | $x^2$ |\n\n- first item\n- second **bold**\n  - nested\n\n1. one\n2. two\n\nEnergy is $E=mc^2$, which costs $5.\n\n$$\n\\int_0^1 x\\,dx = \\tfrac{1}{2}\n$$\n\n\`\`\`ts\n${FENCE}\n\`\`\`\n\nDone. End of reply.\n`;

test.describe('streamed markdown', () => {
  test('an open code fence paints line by line and every frame equals a cold render', async ({ page }) => {
    const result = await page.evaluate(async reply => {
      const { markdownHtml } = await import('/src/dom.ts');
      const { streamMarkdown } = await import('/src/streaming-markdown.ts');
      const cold = async (value: string) => { const t = document.createElement('template'); t.innerHTML = await markdownHtml(value, false); return t.innerHTML; };
      const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
      const host = document.createElement('div'); document.body.append(host);
      const open = reply.indexOf('```ts\n') + 6, close = reply.lastIndexOf('```');
      const mismatches: number[] = [];
      let lineByLine = 0, checked = 0;
      const ends = [...Array.from({ length: Math.ceil((close - open) / 397) }, (_, i) => open + i * 397), reply.length];
      for (const end of ends) {
        const value = reply.slice(0, end), expected = await cold(value);
        streamMarkdown(host, value);
        for (let i = 0; i < 40 && host.innerHTML !== expected; i++) await frame();
        if (host.innerHTML !== expected) mismatches.push(end);
        if (host.querySelector('pre code')?.childNodes.length === 2) lineByLine++;
        checked++;
      }
      return { mismatches, lineByLine, checked };
    }, REPLY);
    expect(result.mismatches).toEqual([]);
    // The fence's complete lines and the streaming line are painted apart while it is open.
    expect(result.lineByLine).toBeGreaterThan(result.checked / 2);
  });

  test('blocks split at a fence under a paragraph render as the whole does, and doubtful fences keep their syntax', async ({ page }) => {
    const samples = [
      'Here is the change:\n```diff\n- a\n+ b\n```\nAnd then:\n~~~ts\nconst x = 1;\n~~~\nDone.\n',
      '- item one\n- item two\n```js\nlet a;\n```\n- after\n',
      '> quoted\n```\ncode\n```\n',
      '| a | b |\n| - | - |\n| 1 | 2 |\n```\ncode\n```\n',
      '<div>\n```\nnot code\n```\n</div>\n\nok\n',
      '```html\n<script src="a.js"></script>\n<!-- c -->\n<details>\n\n[x]: http://a\n```\n\nSee [x].\n',
      'See [x].\n\n- a\n  ```\n  code\nb\n\n[x]: http://y\n',
      'See [x].\n\n<div>\n```\n\n[x]: http://y\n',
      'See [a\\] b].\n\n[a\\]\nb]: https://example.com/\n',
    ];
    const mismatches = await page.evaluate(async list => {
      const { markdownHtml } = await import('/src/dom.ts');
      const { blockBoundaries } = await import('/src/streaming-markdown.ts');
      const render = (text: string) => markdownHtml(text, false);
      const failed: string[] = [];
      for (const sample of list) for (let end = 1; end <= sample.length; end++) {
        const value = sample.slice(0, end), ends = blockBoundaries(value);
        const parts = [0, ...ends].map((start, index) => value.slice(start, ends[index] ?? value.length));
        if ((await Promise.all(parts.map(render))).join('') !== await render(value)) { failed.push(value); break; }
      }
      return failed;
    }, samples);
    expect(mismatches).toEqual([]);
    // The fence right under a paragraph line is a block of its own.
    expect(await page.evaluate(async () => (await import('/src/streaming-markdown.ts')).blockBoundaries('Text:\n```ts\nx\n```\n'))).toEqual([6]);
  });

  for (const [ending, newline] of [['LF', '\n'], ['CRLF', '\r\n']]) {
    for (const [name, block] of [
      ['an indented list closer', ['1) item', '    ~~~', '    nested code', '    ~~~']],
      ['an unindented list closer', ['- ```', '  nested code', '```']],
      ['both kinds of list closer', ['- ```', '  nested code', '```', '- next item', '  ```', '  more code', '  ```']],
      ['a blockquote closer', ['> ```', '> nested code', '> ```']],
    ] as const) {
      test(`${name} with ${ending} preserves streamed and saved paragraphs`, async ({ page }) => {
        const source = ['Intro.', '', 'Before the container.', '', ...block, '', 'After.', ''].join(newline);
        const result = await page.evaluate(async source => {
          const { markdownCache, markdownHtml } = await import('/src/dom.ts');
          const { streamMarkdown } = await import('/src/streaming-markdown.ts');
          const host = document.body.appendChild(document.createElement('div'));
          const mismatches: number[] = [];
          // Split on each side of the line ending, between CR and LF, and inside fence markers.
          const cuts = [...source.matchAll(/\r?\n|```|~~~/g)].flatMap(match => match[0].length === 3
            ? [{ at: match.index! + 2, check: false }, { at: match.index! + 3, check: true }]
            : [{ at: match.index! + match[0].length - 1, check: true }, { at: match.index! + match[0].length, check: true }]);
          for (const { at: cut, check } of cuts) {
            const value = source.slice(0, cut), expected = await markdownHtml(value, false);
            streamMarkdown(host, value);
            // Incomplete inline backtick runs are provisionally closed by the live renderer.
            if (!check) { await new Promise(requestAnimationFrame); continue; }
            for (let i = 0; i < 25 && host.innerHTML !== expected; i++) await new Promise(requestAnimationFrame);
            if (host.innerHTML !== expected) mismatches.push(cut);
          }
          return {
            mismatches,
            paragraph: host.querySelector(':scope > p:last-of-type')?.textContent,
            savedMatches: (await markdownCache.settle(source)) === await markdownHtml(source, false),
          };
        }, source);
        expect(result).toEqual({ mismatches: [], paragraph: 'After.', savedMatches: true });
      });
    }
  }

  test('HTML quoted in fences and a fence right under a paragraph never repaint the settled blocks', async ({ page }) => {
    // Raw HTML and reference-like lines inside fences are code, not syntax spanning the document, and a fence that
    // follows a paragraph line starts a block of its own: the reply settles block by block instead of reparsing whole.
    const config = Array.from({ length: 40 }, (_, i) => `key_${i} = "value ${i}"`).join('\n');
    const reply = `Intro paragraph.\n\nHere is the page:\n\`\`\`html\n<!-- head -->\n<script src="app.js"></script>\n<style>\nbody { margin: 0 }\n</style>\n<details><summary>x</summary></details>\n\`\`\`\nAnd the config:\n\`\`\`toml\n[tool]: value\n${config}\n\`\`\`\n\nDone.\n`;
    const result = await page.evaluate(async value => {
      const { markdownHtml } = await import('/src/dom.ts');
      const { streamMarkdown } = await import('/src/streaming-markdown.ts');
      const cold = async (text: string) => { const t = document.createElement('template'); t.innerHTML = await markdownHtml(text, false); return t.innerHTML; };
      const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
      const host = document.createElement('div'); document.body.append(host);
      const mismatches: number[] = [];
      let intro: Node | null = null, quoted: Node | null = null, replaced = 0, lineByLine = 0;
      for (let end = 20; end < value.length + 53; end += 53) {
        const text = value.slice(0, Math.min(end, value.length)), expected = await cold(text);
        streamMarkdown(host, text);
        for (let i = 0; i < 40 && host.innerHTML !== expected; i++) await frame();
        if (host.innerHTML !== expected) mismatches.push(end);
        const first = host.querySelector(':scope > p'), html = host.querySelector(':scope > pandacode-code');
        if (intro && first !== intro) replaced++;
        if (quoted && html !== quoted && text.includes('And the config')) replaced++;
        intro ??= first;
        if (text.includes('And the config')) quoted ??= html;
        const code = [...host.querySelectorAll('pre code')].at(-1);
        if (text.includes('[tool]') && !text.endsWith('Done.\n') && code?.childNodes.length === 2) lineByLine++;
      }
      host.remove();
      return { mismatches, replaced, lineByLine, intro: Boolean(intro), quoted: Boolean(quoted) };
    }, reply);
    expect(result.mismatches).toEqual([]);
    expect(result.intro && result.quoted).toBe(true);
    expect(result.replaced).toBe(0);
    // The fence under "And the config:" is the open tail, painted line by line.
    expect(result.lineByLine).toBeGreaterThan(3);
  });

  test('bare CR around a fence and reference definition matches a full Markdown render', async ({ page }) => {
    const prefix = 'See [x].\n\n```text\nexample';
    const reply = `${prefix}\r\`\`\`\r[x]: https://example.com/\r`;
    await page.evaluate(async value => {
      const { streamMarkdown } = await import('/src/streaming-markdown.ts');
      const host = document.createElement('div');
      host.id = 'markdown-probe';
      document.body.append(host);
      streamMarkdown(host, value);
    }, prefix);
    await expect(probe(page).locator('pre code')).toHaveText('example');
    const result = await probe(page).evaluate(async (host, value) => {
      const { markdownCache, markdownHtml } = await import('/src/dom.ts');
      const { streamMarkdown } = await import('/src/streaming-markdown.ts');
      streamMarkdown(host as HTMLElement, value);
      const full = await markdownHtml(value, false);
      return { full, saved: await markdownCache.settle(value) };
    }, reply);
    expect(result.saved).toBe(result.full);
    await expect(probe(page).getByRole('link', { name: 'x' })).toHaveAttribute('href', 'https://example.com/');
  });

  test('split CRLF stays incremental across paragraphs, headings, lists and fences', async ({ page }) => {
    const result = await page.evaluate(async () => {
      const { markdownCache, markdownHtml } = await import('/src/dom.ts');
      const { scanBlocks, streamMarkdown } = await import('/src/streaming-markdown.ts');
      const chunks = [
        'First paragraph.\r\n\r\n## Heading\r', '\n\r\nParagraph continued\r', '\non the next line.\r',
        '\n\r\n- first item\r', '\n- second item\r', '\n```text\r', '\nalpha\r\nbe', 'ta\r', '\ngamma\r',
        '\n```\r', '\n\r', '\nAfter the fence.\r\n',
      ];
      const host = document.body.appendChild(document.createElement('div'));
      const cold = document.createElement('template');
      const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
      const whole: number[] = [], mismatches: number[] = [];
      let value = '', scan: ReturnType<typeof scanBlocks> | undefined;
      let codePrefix: ChildNode | null | undefined, keptCodePrefix = false;
      for (const [index, chunk] of chunks.entries()) {
        value += chunk;
        scan = scanBlocks(value, scan);
        if (scan.whole) whole.push(index);
        cold.innerHTML = await markdownHtml(value, false);
        streamMarkdown(host, value);
        for (let i = 0; i < 40 && host.innerHTML !== cold.innerHTML; i++) await frame();
        if (host.innerHTML !== cold.innerHTML) mismatches.push(index);
        const code = host.querySelector('pre code');
        if (value.endsWith('alpha\r\nbe') && code?.childNodes.length === 2) codePrefix = code.firstChild;
        if (value.endsWith('gamma\r')) keptCodePrefix = Boolean(codePrefix && code?.firstChild === codePrefix);
      }
      return { whole, mismatches, keptCodePrefix, savedMatches: (await markdownCache.settle(value)) === await markdownHtml(value, false) };
    });
    expect(result).toEqual({ whole: [], mismatches: [], keptCodePrefix: true, savedMatches: true });
  });

  for (const [name, chunks] of [
    ['a bare CR before a fence close', ['```text\nalpha\n', 'beta\rgamma\r```\n', 'This is prose.\n']],
    ['a bare CR confirmed by the next chunk', ['Intro.\n\nfoo\r', 'bar\n\n', '## More prose\n']],
    ['a terminal bare CR', ['Intro.\n\n```text\nalpha\n', '```\r']],
    ['a fence line with trailing NBSP', ['```text\nalpha\n', '```\u00a0\ninside the fence\n', '\nStill in the fence.\n', '```\n\nNow prose.\n']],
  ] as const) {
    test(`${name} keeps streamed markdown equal to a full render`, async ({ page }) => {
      const mismatches = await page.evaluate(async chunks => {
        const { markdownHtml } = await import('/src/dom.ts');
        const { streamMarkdown } = await import('/src/streaming-markdown.ts');
        const host = document.createElement('div'), cold = document.createElement('template');
        document.body.append(host);
        const frame = () => new Promise(resolve => requestAnimationFrame(resolve));
        const mismatches: { value: string; streamed: string; full: string }[] = [];
        let value = '';
        for (const chunk of chunks) {
          value += chunk;
          cold.innerHTML = await markdownHtml(value, false);
          streamMarkdown(host, value);
          for (let i = 0; i < 40 && host.innerHTML !== cold.innerHTML; i++) await frame();
          if (host.innerHTML !== cold.innerHTML) mismatches.push({ value, streamed: host.innerHTML, full: cold.innerHTML });
        }
        return mismatches;
      }, chunks);
      expect(mismatches).toEqual([]);
    });
  }

  test('a reply streamed through agent events ends equal to a cold render and redraws from the cache', async ({ page }) => {
    await page.route('**/src/preview.ts*', async route => {
      const response = await route.fetch();
      const source = await response.text();
      const patches: [string, string][] = [
        ['const output = shortReply ? "All tests pass in the preview." :', 'const output = window.__markdownReply ?? (shortReply ? "All tests pass in the preview." : null) ??'],
        ['cursor + 13)', 'cursor + 61)'], ['cursor += 13', 'cursor += 61'], [': 70 : 24)', ': 70 : 4)'], // the tick's normal pace (`?slowturn` has its own)
      ];
      for (const [from] of patches) expect(source).toContain(from);
      await route.fulfill({ response, body: patches.reduce((body, [from, to]) => body.replace(from, to), source) });
    });
    await page.goto('/?trace');
    await expect(page.locator('.workspace')).toBeVisible({ timeout: 15_000 });
    await page.evaluate(reply => { (window as any).__markdownReply = reply; }, REPLY);
    await page.getByRole('button', { name: 'New task ⌘ N', exact: true }).click();
    // Type only once the New task page has drawn; before that the prompt still belongs to the thread that was open.
    await expect(page.getByRole('heading', { name: /^What should we build in/ })).toBeVisible();
    const prompt = page.getByRole('textbox', { name: 'Message your coding agent', exact: true });
    await prompt.fill('Stream the Markdown reply');
    await expect(prompt).not.toHaveAttribute('data-session-id', /^pending-draft:/);
    await prompt.press('Enter');
    const transcript = page.getByRole('log', { name: 'Conversation', exact: true });
    const reply = transcript.locator('.agent-message .message-content').filter({ hasText: 'End of reply.' });
    await expect(reply).toHaveCount(1, { timeout: 15_000 });
    await expect(page.getByRole('button', { name: 'Stop task', exact: true })).toBeHidden();
    const cold = () => page.evaluate(async value => {
      const { markdownHtml } = await import('/src/dom.ts');
      const template = document.createElement('template'); template.innerHTML = await markdownHtml(value, false);
      return template.innerHTML;
    }, REPLY);
    const expected = await cold();
    expect(expected).toContain('<table>');
    expect(expected).toContain('class="katex');
    await expect.poll(() => reply.evaluate(node => node.innerHTML)).toBe(expected);
    // The finished reply is cached; mark the entry so a redraw from it is told apart from a parse.
    const cached = await page.evaluate(async value => {
      const { markdownCache } = await import('/src/dom.ts');
      const html = markdownCache.get(value);
      if (html !== undefined) markdownCache.set(value, `${html}<!--from-cache-->`);
      return html;
    }, REPLY);
    expect(cached).toBe(expected);
    const task = await page.locator('.task-item.selected').getAttribute('data-id');
    // Visit three other non-empty threads to evict leftRowsCache (limit 2), so returning redraws from markdownCache.
    for (const [id, marker] of [['session-1', 'Search feels a little slow'], ['session-7', 'Show every kind of tool you can run.'], ['session-5', 'Make search ignore case and accents']] as const) {
      await page.locator(`.task-item[data-id="${id}"]`).click();
      await expect(transcript).toContainText(marker);
    }
    await expect(reply).toHaveCount(0);
    await page.locator(`.task-item[data-id="${task}"]`).click();
    await expect.poll(() => reply.evaluate(node => node.innerHTML)).toBe(`${expected}<!--from-cache-->`);
  });
});
