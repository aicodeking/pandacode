import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { inline, table } from '../website/src/lib/changelog-table.ts';

const copy = [
  '| Copy | v0.3.165 (s) | v0.3.171 (s) | v0.3.172 candidate (s) |',
  '| --- | --- | --- | --- |',
  '| cold | 0.864 | 0.889 | 0.873 |',
  '| warm | 0.722 | 0.732 | 0.762 |',
].join('\n');

test('a pipe table with outer pipes and one delimiter per column renders headers and rows', () => {
  assert.deepEqual(table(copy), {
    kind: 'table',
    headers: ['Copy', 'v0.3.165 (s)', 'v0.3.171 (s)', 'v0.3.172 candidate (s)'],
    rows: [['cold', '0.864', '0.889', '0.873'], ['warm', '0.722', '0.732', '0.762']],
  });
});

test('table cells get the inline formatting and alignment delimiters are accepted', () => {
  const rendered = table([
    '| Operation | `Speedup` | **Notes** | Link |',
    '| :--- | :---: | ---: | --- |',
    '| `startup_open_reopen` | **2.54×** | a < b & "c" | [docs](https://example.dev/x) |',
  ].join('\n'));
  assert.deepEqual(rendered.headers, ['Operation', '<code>Speedup</code>', '<strong>Notes</strong>', 'Link']);
  assert.deepEqual(rendered.rows, [[
    '<code>startup_open_reopen</code>',
    '<strong>2.54×</strong>',
    'a &lt; b &amp; &quot;c&quot;',
    '<a href="https://example.dev/x" target="_blank" rel="noopener noreferrer">docs</a>',
  ]]);
});

test('a chunk that is not a well-formed table is left to the paragraph renderer', () => {
  const header = '| a | b |';
  const delimiters = '| --- | --- |';
  assert.equal(table(header), undefined, 'a header alone is not a table');
  assert.equal(table(`${header}\nSecond line is prose`), undefined, 'every line needs outer pipes');
  assert.equal(table(`${header}\n| --- |`), undefined, 'one delimiter cell per column');
  assert.equal(table(`${header}\n| - | --- |`), undefined, 'delimiter cells are at least three dashes');
  assert.equal(table(`${header}\n| --- | text |`), undefined, 'the second line must be the delimiter row');
  assert.equal(table(`${header}\n${delimiters}\n| 1 |`), undefined, 'every row has the header count');
  assert.equal(table(`${header}\n${delimiters}\n| 1 | 2 | 3 |`), undefined, 'no extra cells either');
  assert.equal(table(`${header}\n${delimiters}\n| 1 | 2`), undefined, 'an unterminated row');
  assert.deepEqual(table(`${header}\n${delimiters}`)?.rows, [], 'a header with no rows is an empty table');
});

test('the tables in releases/0.3.172.md render with their cells intact', async () => {
  const notes = await readFile(new URL('../releases/0.3.172.md', import.meta.url), 'utf8');
  const tables = notes.split(/\n\s*\n/).map(chunk => chunk.trim()).filter(chunk => chunk.startsWith('|'));
  assert.ok(tables.length >= 3, `expected the steady-state, first-open and speedup tables, found ${tables.length}`);
  const cells = chunk => chunk.split('\n').map(line => line.slice(1, -1).split('|').map(cell => cell.trim()));
  for (const chunk of tables) {
    const rendered = table(chunk);
    assert.ok(rendered, `release table did not render:\n${chunk}`);
    const [headers, , ...rows] = cells(chunk);
    assert.deepEqual(rendered.headers.map(cell => cell.replaceAll(/<[^>]+>/g, '').replaceAll('`', '')), headers);
    assert.equal(rendered.rows.length, rows.length);
    for (const row of rendered.rows) assert.equal(row.length, headers.length, 'every row has the header count');
  }
  // The first-open table has no markup, so its cells render verbatim.
  const firstOpen = tables.find(chunk => chunk.startsWith('| Copy |'));
  assert.ok(firstOpen, 'the first-open table is missing');
  assert.deepEqual(table(firstOpen).rows, cells(firstOpen).slice(2));
  assert.equal(inline('plain'), 'plain');
});
