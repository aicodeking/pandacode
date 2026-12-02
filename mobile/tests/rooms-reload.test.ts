/// <reference types="node" />
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { postThenReload, refreshAll } from '../src/ui/hub/refresh.ts';

const read = (path: string) => readFileSync(new URL(`../src/${path}`, import.meta.url), 'utf8');

test('pull-to-refresh reloads every shown part together, skipping hidden ones', async () => {
  const calls: string[] = [];
  await refreshAll([async () => { calls.push('rooms'); }, null, async () => { calls.push('room'); }, undefined]);
  assert.deepEqual(calls.sort(), ['room', 'rooms']);
});

test('a post reloads the timeline after it lands; a failed post does not', async () => {
  const calls: string[] = [];
  await postThenReload(async () => { calls.push('post'); }, async () => { calls.push('reload'); });
  assert.deepEqual(calls, ['post', 'reload']);
  calls.length = 0;
  await assert.rejects(postThenReload(async () => { calls.push('post'); throw new Error('refused'); }, async () => { calls.push('reload'); }), /refused/);
  assert.deepEqual(calls, ['post']);
  await postThenReload(async () => undefined, null);
});

test('the Rooms screen wires the post and pull-to-refresh reloads to the open room', () => {
  const source = read('app/rooms.tsx');
  assert.match(source, /postThenReload\(\(\) => postToRoom\(device, room\.id, value\), reload\)/, 'a post reloads the timeline');
  assert.match(source, /<Composer device=\{device\} room=\{value\} canPost=\{canPost\} reload=\{reload\} \/>/);
  assert.match(source, /refreshAll\(\[reload, roomReload\.current\]\)/, 'pull-to-refresh reloads the open room too');
  assert.match(source, /register\(reload\);\s*return \(\) => register\(null\);/, 'the open room registers its reload while shown');
  assert.match(source, /<RoomBody device=\{device\} room=\{room\} register=\{register\} \/>/);
});
