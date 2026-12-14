/// <reference types="node" />
import assert from 'node:assert/strict';
import test from 'node:test';
import { BOARD_UNAVAILABLE, boardName, boardRoute, generativeParts, parseBlock, parseBoard } from '../src/store/generative.ts';

test('a ```board fence becomes a generative block', () => {
  const parts = generativeParts('Here:\n```board\n{"name":"home.html","caption":"Landing"}\n```\nDone');
  assert.deepEqual(parts.map(p => p.kind), ['text', 'block', 'text']);
  assert.deepEqual(parseBlock('board', '{"name":"home.html","caption":"Landing"}'), { kind: 'board', name: 'home.html', label: 'home', caption: 'Landing' });
  assert.deepEqual(parseBoard('.pandacode/design/pricing'), { kind: 'board', name: 'pricing.html', label: 'pricing', route: 'pricing' });
  assert.equal(parseBoard('{"name":"a.html","title":"Home page"}')?.label, 'Home page');
});

test('bidi and invisible characters are stripped from the caption and title', () => {
  const board = parseBoard('{"name":"a.html","title":"Ho\\u202Eme\\u200B","caption":"\\u2066Cap\\u2069tion\\uFEFF\\u0007"}');
  assert.equal(board?.label, 'Home');
  assert.equal(board?.caption, 'Caption');
});

test('an invalid name or invalid JSON shows the Board unavailable card', () => {
  for (const source of ['{"name":"../etc/passwd"}', '{"name":"a b.html"}', '{"name":"con.html"}', '{"name":"ho\\u202Eme.html"}', '{nope', '{}', 'one\ntwo', `{"name":"${'a'.repeat(5000)}"}`]) {
    assert.deepEqual(parseBlock('board', source), { kind: 'boardError', message: BOARD_UNAVAILABLE }, source);
  }
  assert.equal(boardName('.hidden'), null);
  assert.equal(boardName('a..b'), null);
  assert.equal(boardName('ok'), 'ok.html');
});

test('tapping a board opens Design with the thread’s device and session', () => {
  assert.deepEqual(boardRoute({ deviceId: 'mac', sessionId: 's1' }, 'home.html'), { pathname: '/design', params: { device: 'mac', session: 's1', name: 'home.html' } });
});

test('N20: a ```ui design-board view renders a board card, nested or not', () => {
  const block = parseBlock('ui', JSON.stringify({ type: 'grid', children: [{ type: 'design-board', name: 'a.html', title: 'Option A' }, { type: 'design-board', name: '../x' }] }));
  assert.equal(block.kind, 'view');
  const grid = (block as Extract<typeof block, { kind: 'view' }>).view as { type: string; children: { type: string; board: unknown; error?: string }[] };
  assert.equal(grid.children[0].type, 'design-board');
  assert.deepEqual(grid.children[0].board, { kind: 'board', name: 'a.html', label: 'Option A' });
  assert.equal(grid.children[1].board, null);
  assert.match(grid.children[1].error ?? '', /valid artboard/);
});

test('N20: an invalid ```board fence is a Board unavailable card, not raw code', () => {
  assert.equal(parseBlock('board', 'not a / board').kind, 'boardError');
  assert.equal(parseBlock('board', '{').kind, 'boardError');
});

test('N20: a bare stem keeps its spelling for the host, a .html name does not', () => {
  assert.equal(parseBoard('Home')?.route, 'Home');
  assert.equal(parseBoard('Home')?.name, 'Home.html');
  assert.equal(parseBoard('home.html')?.route, undefined);
});
