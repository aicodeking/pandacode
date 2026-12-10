import test from 'node:test';
import assert from 'node:assert/strict';
import { mergeSavedActivity, savedActivity } from '../src/live-restore.ts';

const tool = (id, status = 'completed') => ({ id, name: 'Bash', status, input: `{"command":"echo ${id}"}`, output: status === 'running' ? '' : id });
const row = (id, value) => ({ id, role: 'tool', content: JSON.stringify({ type: 'tool_activity', version: 1, ...value }) });
const said = (id, content) => ({ id, role: 'assistant', content });

test('saved rows become live steps under the live tool key, narration as commentary', () => {
  const entries = savedActivity([said(1, 'Checking the logs.'), row(2, tool('a')), { id: 3, role: 'error', content: 'boom' }, said(4, '  ')]);
  assert.deepEqual(entries.map(entry => entry.key), ['saved:1', 'tool:a']);
  assert.equal(entries[0].commentary, true);
  assert.equal(entries[1].content.id, 'a');
});

test('a card emptied off screen gets every saved step back, in order', () => {
  const merged = mergeSavedActivity([], [said(1, 'First.'), row(2, tool('a')), row(3, tool('b')), said(4, 'Then.'), row(5, tool('c', 'running'))]);
  assert.deepEqual(merged.map(entry => entry.key), ['saved:1', 'tool:a', 'tool:b', 'saved:4', 'tool:c']);
});

test('a live entry for the same tool wins over its saved row, and keeps the saved position', () => {
  const live = [{ key: 'tool:c', content: tool('c') }, { key: 'tool:d', content: tool('d', 'running') }];
  const merged = mergeSavedActivity(live, [row(2, tool('a')), row(5, tool('c', 'running'))]);
  assert.deepEqual(merged.map(entry => entry.key), ['tool:a', 'tool:c', 'tool:d']);
  assert.equal(merged[1], live[0]);
  assert.equal(merged[1].content.status, 'completed');
});

test('narration already in the card is not repeated, and text still streaming stays in the reply', () => {
  const live = [{ key: 'commentary:-4', content: 'Looking around.', commentary: true }, { key: 'tool:b', content: tool('b') }];
  const merged = mergeSavedActivity(live, [said(1, 'Looking around.'), row(2, tool('a')), row(3, tool('b')), said(4, 'Writing the answer.')], 'Writing the answer.');
  assert.deepEqual(merged.map(entry => entry.key), ['commentary:-4', 'tool:a', 'tool:b']);
});

test('nothing new to merge returns the live list itself', () => {
  const live = [{ key: 'tool:a', content: tool('a') }];
  assert.equal(mergeSavedActivity(live, [row(2, tool('a'))]), live);
  assert.equal(mergeSavedActivity(live, []), live);
});

test('live errors stay after the restored steps', () => {
  const live = [{ key: 'error:-1', content: 'Error: x', statusOnly: true }];
  const merged = mergeSavedActivity(live, [row(2, tool('a'))]);
  assert.deepEqual(merged.map(entry => entry.key), ['tool:a', 'error:-1']);
});
