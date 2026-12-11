import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync } from 'node:fs';
import { blockBoundaries, scanBlocks } from '../../src/streaming-markdown.ts';
import { renderMd4c } from '../helpers/transcript-scroll.mjs';

test('block scans share offset storage along a stream and isolate divergent snapshots', () => {
  let value = 'Start.\n', scan = scanBlocks(value);
  value += '\nParagraph 0.\n';
  scan = scanBlocks(value, scan);
  const earlyValue = value, early = scan, earlyOffsets = scan.offsets;
  assert.ok(Array.isArray(early._buf), 'the scan has a reusable backing array');
  for (let i = 1; i <= 1000; i++) {
    value += `\nParagraph ${i}.\n`;
    scan = scanBlocks(value, scan);
    assert.equal(scan._buf, early._buf, 'forward scans reuse the backing offsets array');
  }
  assert.equal(scan.offsets.length, 1001);
  assert.deepEqual(blockBoundaries(earlyValue, early), [8]);
  assert.deepEqual(earlyOffsets, [8]);

  const branchValue = `${earlyValue}\nAnother paragraph.\n\nAnd one more.\n`;
  const branch = scanBlocks(branchValue, early);
  assert.notEqual(branch._buf, scan._buf);
  assert.deepEqual(blockBoundaries(branchValue, branch), blockBoundaries(branchValue));
  const editedValue = branchValue.replace('Start.', 'Other!');
  const edited = scanBlocks(editedValue, branch);
  assert.notEqual(edited._buf, branch._buf);
  assert.deepEqual(blockBoundaries(editedValue, edited), blockBoundaries(editedValue));
  assert.deepEqual(blockBoundaries(value, scan), blockBoundaries(value));
  assert.deepEqual(early.offsets, earlyOffsets);
});

test('trusted GFM table appends keep parser and scanner input linear and preserve final HTML', async t => {
  const { chromium } = await import('@playwright/test');
  const executablePath = [process.env.PANDACODE_TEST_CHROME, '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome', '/usr/bin/google-chrome', chromium.executablePath()]
    .find(path => path && existsSync(path));
  if (!executablePath) { t.skip('Chromium is needed to compare the sanitized DOM'); return; }
  const { createServer } = await import('vite');
  const server = await createServer({ configFile: false, optimizeDeps: { noDiscovery: true, include: [] }, server: { host: '127.0.0.1', watch: null, hmr: false } });
  try {
    await server.listen(0);
    const browser = await chromium.launch({ executablePath });
    try {
      const page = await browser.newPage();
      await page.route('**/table-test.html', route => route.fulfill({ contentType: 'text/html', body: '<!doctype html>' }));
      await page.route('**/src/vendor/enriched-markdown/md4c.js*', async route => {
        const response = await route.fetch();
        // Count the UTF-8 input at the actual Wasm call, including any fallback renders.
        const source = (await response.text()).replace(/export default (\w+);/, `export default async options => {
          const wasm = await $1(options), cwrap = wasm.cwrap;
          wasm.cwrap = (name, ...args) => {
            const run = cwrap(name, ...args);
            return name === 'parseMarkdown' ? (text, ...flags) => {
              window.parserBytes += new TextEncoder().encode(text).length;
              return run(text, ...flags);
            } : run;
          };
          return wasm;
        };`);
        await route.fulfill({ response, body: source });
      });
      await page.route('**/src/streaming-markdown.ts*', async route => {
        const response = await route.fetch();
        const source = (await response.text()).replace(/function scanFrom\(markdown, start\)\s*\{/, `$&
          window.scanUnits += markdown.length - (start.readLen ?? start.read.length);
        `);
        await route.fulfill({ response, body: source });
      });
      await page.goto(`http://127.0.0.1:${server.httpServer.address().port}/table-test.html`);
      const totals = await page.evaluate(async () => {
        window.parserBytes = window.scanUnits = 0;
        const { markdownCache, markdownHtml } = await import('/src/dom.ts');
        const { decorateFileLinks } = await import('/src/file-links.ts');
        const { streamMarkdown } = await import('/src/streaming-markdown.ts');
        const frame = new Map();
        let nextFrame = 0;
        window.requestAnimationFrame = callback => { frame.set(++nextFrame, callback); return nextFrame; };
        window.cancelAnimationFrame = id => { frame.delete(id); };
        const tasks = new MessageChannel();
        const nextTask = () => new Promise(resolve => { tasks.port1.onmessage = resolve; tasks.port2.postMessage(null); });
        const header = 'Intro.\n\n| Left | Center | Right |\n| :--- | :---: | ---: |\n';
        await markdownHtml(header, false);
        const check = (condition, message) => { if (!condition) throw new Error(message); };
        check(window.parserBytes > 0, 'Wasm input instrumentation is active');
        const paint = async (host, value, ready, options) => {
          streamMarkdown(host, value, undefined, options);
          const deadline = performance.now() + 5000;
          while (!ready()) {
            check(performance.now() < deadline, `Paint did not settle for ${value.slice(-160)}`);
            for (const [id, callback] of [...frame]) if (frame.delete(id)) callback(performance.now());
            await nextTask();
          }
        };
        const sameHtml = async (host, value) => {
          const saved = await markdownCache.settle(value);
          const full = await markdownHtml(value, false);
          const cold = document.createElement('template');
          cold.innerHTML = full;
          decorateFileLinks(cold.content, host);
          check(host.innerHTML === cold.innerHTML, `Streamed DOM differs from full render for ${value.slice(-160)}`);
          check(saved === full, `Cached HTML differs from full render for ${value.slice(-160)}`);
        };
        const totals = [];
        const startsWith = String.prototype.startsWith, slice = String.prototype.slice;
        let prefixUnits = 0;
        // Count comparisons and copies of the accumulated scanned prefix, separately from the new delta.
        String.prototype.startsWith = function (prefix, at = 0) {
          if (!at && prefix.length > header.length && startsWith.call(prefix, header)) prefixUnits += prefix.length;
          return startsWith.call(this, prefix, at);
        };
        String.prototype.slice = function (start, end) {
          if (start === 0 && end > header.length && startsWith.call(this, header)) prefixUnits += end;
          return slice.call(this, start, end);
        };
        for (const count of [500, 1000, 2000]) {
          const host = document.body.appendChild(document.createElement('div'));
          let value = header;
          window.parserBytes = window.scanUnits = prefixUnits = 0;
          await paint(host, value, () => Boolean(host.querySelector('thead')), { append: true });
          let firstRow;
          for (let i = 0; i < count; i++) {
            value += i % 2 ? `| *row ${i}* | missing |\n` : `| row ${i} \`a|b\` | escaped \\| pipe | [web](https://example.com/) | extra |\n`;
            const before = window.parserBytes;
            await paint(host, value, () => host.querySelector('tbody')?.childElementCount === i + 1, { append: true });
            check(window.parserBytes - before < 512, `md4c received ${window.parserBytes - before} bytes for a single appended row`);
            firstRow ??= host.querySelector('tbody tr');
            check(host.querySelector('tbody tr') === firstRow, 'settled rows retain their DOM identity');
          }
          check(window.scanUnits >= value.length, 'delta scan instrumentation is active');
          totals.push({ parser: window.parserBytes, scan: window.scanUnits + prefixUnits, prefix: prefixUnits });
          await sameHtml(host, value);
          value += '\nFollow-up paragraph.\n';
          await paint(host, value, () => host.lastElementChild?.textContent === 'Follow-up paragraph.');
          await sameHtml(host, value);
          host.remove();
        }
        String.prototype.startsWith = startsWith;
        String.prototype.slice = slice;

        const host = document.body.appendChild(document.createElement('div'));
        const settled = header + '| **Complete** | [reference] | c |\n';
        await paint(host, settled, () => Boolean(host.querySelector('tbody strong')));
        const first = host.querySelector('tbody tr');
        await paint(host, settled + '| [open](https://exa', () => host.querySelector('.md-open-link')?.textContent === 'open');
        await paint(host, settled + '| `open|span', () => host.querySelector('tbody code')?.textContent === 'open|span');
        const closed = settled + '| [local](src/app.ts) | `open|span` |\n| extra row |\n| short';
        await paint(host, closed, () => host.querySelector('tbody tr:last-child')?.textContent === 'short');
        check(host.querySelector('tbody tr') === first, 'changing the open row leaves the settled row in place');
        check(!host.querySelector('a[href="src/app.ts"]'), 'new rows decorate local file links');
        await sameHtml(host, closed);
        const edited = closed.replace('**Complete**', '**Replaced**');
        await paint(host, edited, () => host.querySelector('tbody strong')?.textContent === 'Replaced');
        await sameHtml(host, edited);

        // An append to a queued edit must validate against the last scan, which predates that edit.
        const queuedEdit = edited.replace('Intro.', 'Other.');
        streamMarkdown(host, queuedEdit);
        const appended = queuedEdit + ' cell |\n';
        await paint(host, appended, () => host.querySelector('tbody tr:last-child')?.textContent === 'short cell', { append: true });
        await sameHtml(host, appended);
        await paint(host, closed, () => host.querySelector('tbody strong')?.textContent === 'Complete');
        for (const suffix of ['\n- A list.\n', '\n```ts\nlet x = 1;\n```\n', '\n\n<div>\nRaw HTML\n</div>\n', '\n\n[reference]: https://example.com/\n', '\rnew line\n', '\0ignored\n']) {
          const interrupted = closed + suffix, cold = document.createElement('template');
          cold.innerHTML = await markdownHtml(interrupted, false);
          decorateFileLinks(cold.content, host);
          await paint(host, interrupted, () => host.innerHTML === cold.innerHTML);
          await sameHtml(host, interrupted);
        }
        return totals;
      });
      t.diagnostic(`500, 1,000 and 2,000 rows (md4c bytes, scan and prefix code units): ${JSON.stringify(totals)}`);
      for (const [metric, cap] of [['parser', 400_000], ['scan', 400_000]]) {
        assert.ok(totals[0][metric] > 0 && totals[2][metric] < cap, `${metric} stays below ${cap} at 2,000 rows`);
        assert.ok(totals[1][metric] <= totals[0][metric] * 2.1 && totals[2][metric] <= totals[1][metric] * 2.1, `${metric} input scales linearly`);
      }
      assert.ok(totals.every(total => total.prefix === 0), 'trusted appends never compare or copy the scanned prefix');
    } finally { await browser.close(); }
  } finally { await server.close(); }
});

test('streaming Markdown splits an inline pipe before a fence with bounded parser input', async t => {
  const fixture = 'Summary\n\nUse `a | b` to connect the commands:\n```sh\na | b\n```\n\nNext section.\n\nAnother paragraph.\n';
  const expected = await renderMd4c(fixture);
  assert.match(expected, /<pre dir="ltr"><code dir="ltr" class="language-sh">a \| b\n<\/code>/);
  let scan, settledAt = 0, settledHtml = '', maxInput = 0;
  const paint = async value => {
    scan = scanBlocks(value, scan);
    assert.equal(scan.whole, false);
    const tailAt = blockBoundaries(value, scan).at(-1) ?? 0;
    maxInput = Math.max(maxInput, Buffer.byteLength(value.slice(settledAt)));
    if (tailAt > settledAt) settledHtml += await renderMd4c(value.slice(settledAt, tailAt));
    settledAt = tailAt;
    return settledHtml + await renderMd4c(value.slice(tailAt));
  };

  for (let end = 1; end <= fixture.length; end++) {
    const prefix = fixture.slice(0, end);
    assert.equal(await paint(prefix), await renderMd4c(prefix), JSON.stringify(prefix));
  }
  let value = fixture, html;
  for (let delta = 0; delta < 1000; delta++) {
    value += `\nParagraph ${delta}.\n`;
    html = await paint(value);
  }
  assert.equal(html, await renderMd4c(value));
  assert.ok(maxInput <= 64, `largest delta parsed ${maxInput} bytes`);
  t.diagnostic(`Largest delta parsed ${maxInput} bytes across fixture prefixes and 1,000 appended paragraphs`);
});

test('streaming Markdown preserves md4c tables followed immediately by fence lines', async () => {
  for (const table of ['| a | b |\n| --- | --- |', 'a | b\n--- | ---', '| a |\n| - |', 'a\n    | :--: |', 'a | b\n| --- |']) {
    const value = `Summary\n\n${table}\n\`\`\`sh\ncode\n\`\`\`\n\nNext section.\n`;
    const expected = await renderMd4c(value);
    assert.match(expected, /<table>/, table);
    assert.doesNotMatch(expected, /<pre\b/, table);
    const ends = blockBoundaries(value);
    const parts = [0, ...ends].map((start, index) => value.slice(start, ends[index]));
    assert.equal((await Promise.all(parts.map(renderMd4c))).join(''), expected, table);
  }
});

test('streaming Markdown keeps autolinks before a fence incremental with bounded md4c input', async t => {
  const fence = '```sh\necho hi\n```\n\nNext.\n';
  let value = `<https://example.com>\n${fence}`, scan, settledAt = 0, settledHtml = '';
  let parserBytes = 0, maxDeltaBytes = 0, html;
  for (let delta = -1; delta < 1000; delta++) {
    if (delta >= 0) value += `\nParagraph ${delta}.\n`;
    scan = scanBlocks(value, scan);
    const tailAt = blockBoundaries(value, scan).at(-1) ?? 0;
    const bytes = Buffer.byteLength(value.slice(settledAt));
    parserBytes += bytes;
    if (delta >= 0) maxDeltaBytes = Math.max(maxDeltaBytes, bytes);
    if (tailAt > settledAt) settledHtml += await renderMd4c(value.slice(settledAt, tailAt));
    settledAt = tailAt;
    html = settledHtml + await renderMd4c(value.slice(tailAt));
  }
  t.diagnostic(`md4c parsed ${parserBytes} bytes total and at most ${maxDeltaBytes} bytes per appended paragraph`);
  assert.equal(scan.whole, false);
  assert.equal(html, await renderMd4c(value));
  assert.ok(maxDeltaBytes <= 40 && parserBytes <= 40_100, `parsed ${parserBytes} cumulative bytes`);

  for (const link of ['<https://example.com>', '<user@example.com>', '<mailto:user@example.com>', '<pre:example>', '<details:example>']) {
    const input = `${link}\n${fence}`;
    let scan;
    for (let end = 1; end <= input.length; end++) {
      scan = scanBlocks(input.slice(0, end), scan);
      assert.equal(scan.whole, false, input.slice(0, end));
    }
    assert.deepEqual(scan.offsets, [link.length + 1, input.indexOf('Next.')]);
    const expected = await renderMd4c(input);
    assert.match(expected, /<a href=/, link);
    assert.match(expected, /<pre dir="ltr">/, link);
    const parts = [0, ...scan.offsets].map((start, index) => input.slice(start, scan.offsets[index]));
    assert.equal((await Promise.all(parts.map(renderMd4c))).join(''), expected, link);
  }
});

test('streaming Markdown preserves md4c HTML blocks immediately before fence lines', async () => {
  for (const html of ['<div>', '</div>', '<table>', '<pre>', '<pre\n class="sample">', '<script type="text/plain">', '<!--', '<?', '<!DOCTYPE html>', '<![CDATA[', '<custom-tag attr="value">']) {
    const value = `Summary\n\n${html}\n\`\`\`sh\necho hi\n\`\`\`\n\nNext.\n`;
    let scan;
    for (let end = 1; end <= value.length; end++) {
      const prefix = value.slice(0, end);
      scan = scanBlocks(prefix, scan);
      const ends = blockBoundaries(prefix, scan);
      const parts = [0, ...ends].map((start, index) => prefix.slice(start, ends[index]));
      assert.equal((await Promise.all(parts.map(renderMd4c))).join(''), await renderMd4c(prefix), JSON.stringify(prefix));
    }
    assert.equal(scan.whole, true, html);
  }
});

test('streaming Markdown keeps other blocks before a table-like delimiter and fence incremental', async () => {
  for (const header of ['# Summary', 'Summary\n===', '* * *', '> Quote', '- Item', '1. Item', '    Code']) {
    const value = `${header}\n---|---\n\`\`\`sh\ncode\n\`\`\`\n\nNext.\n`;
    let scan;
    for (let end = 1; end <= value.length; end++) {
      const prefix = value.slice(0, end);
      scan = scanBlocks(prefix, scan);
      assert.equal(scan.whole, false, JSON.stringify(prefix));
      const ends = blockBoundaries(prefix, scan);
      const parts = [0, ...ends].map((start, index) => prefix.slice(start, ends[index]));
      assert.equal((await Promise.all(parts.map(renderMd4c))).join(''), await renderMd4c(prefix), JSON.stringify(prefix));
    }
    assert.deepEqual(scan.offsets, [value.indexOf('```'), value.indexOf('Next.')]);
  }
});
