import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { registerHooks } from 'node:module';

/* What the window says about a queue meant for another computer (src/message-queue.ts) and about a stop its host
 * confirmed after the user took the prompt back (src/remote-progress.ts). */
globalThis.document = { addEventListener() {}, querySelector: () => null };
const hooks = registerHooks({
  resolve: (name, context, next) => next(/^\.\.?\/[\w/-]+$/.test(name) ? `${name}.ts` : name, context),
  load(url, context, next) {
    if (url.endsWith('/bridge.ts')) return { format: 'module', source: 'export const subscribe = async () => () => {}, call = async () => null, webMode = false;', shortCircuit: true };
    if (url.endsWith('/dom.ts')) return { format: 'module', source: 'export const escape = x => String(x).replace(/</g, "&lt;").replace(/>/g, "&gt;"), icon = name => `<svg data-icon="${name}"></svg>`;', shortCircuit: true };
    if (url.endsWith('/app-mentions.ts')) return { format: 'module', source: 'export const unattendedMarks = () => undefined;', shortCircuit: true };
    return next(url, context);
  },
});
const { queuePanel, queueFocus, HOLD_LABEL } = await import('../src/message-queue.ts');
const { onRemoteStartProgress, remoteStartStrip, trackRemoteStart } = await import('../src/remote-progress.ts');
hooks.deregister();

const panel = (extra = {}, entry = {}) => queuePanel({
  entries: [{ id: 'q1', sessionId: 's', position: 0, text: 'Then deploy it there', attachments: [], createdAt: 1, updatedAt: 1, ...entry }],
  hold: null, running: false, steerable: true, sendable: true, editingId: null, busy: false, steering: new Set(), ...extra,
});
const words = html => html.replace(/<[^>]*>/g, ' ').replace(/\s+/g, ' ').trim();

test('a queue meant for another computer says so, whatever holds it', () => {
  for (const hold of ['restart', 'failed', 'stopped', null]) {
    const html = panel({ hold }, { elsewhere: true });
    assert.equal(words(html), 'Queued 1 Meant for another computer. Not sent. Run on this computer Then deploy it there Run on this computer', String(hold));
    assert.match(html, /data-action="queue-resume" >Run on this computer</);
    assert.match(html, /data-action="queue-send-now" title="Run on this computer" aria-label="Run on this computer: Then deploy it there"/);
  }
});

test('every other queue keeps its words', () => {
  for (const [hold, label] of Object.entries(HOLD_LABEL)) {
    const html = panel({ hold });
    assert.equal(words(html), `Queued 1 ${label}${hold === 'limited' ? '' : ' Resume'} Then deploy it there Send now`);
    assert.doesNotMatch(html, /another computer|this computer/);
  }
  assert.match(words(panel()), /Sending next…/);
  // While its start is pending, the agent there is what it waits for.
  assert.equal(words(panel({ running: true }, { elsewhere: true })), words(panel({ running: true })));
});

test('while a start is pending a queue says once what it waits for, with no Steer, Send now or Resume', () => {
  const buttons = html => [...html.matchAll(/data-action="([^"]+)"/g)].map(match => match[1]);
  const two = [1, 2].map(n => ({ id: `q${n}`, sessionId: 's', position: n, text: `Step ${n}`, attachments: n === 2 ? [{ kind: 'path', path: 'a.ts' }] : [], createdAt: 1, updatedAt: 1, elsewhere: true }));
  for (const hold of [null, 'failed', 'restart']) {
    const html = panel({ entries: two, hold, running: true, starting: 'Office <Mac>' });
    assert.equal(html.split('Sends after Office &lt;Mac&gt; starts the task.').length, 2, 'once, escaped');
    assert.doesNotMatch(html, /Office <Mac>|aria-hidden="true">Sends/);
    assert.deepEqual(buttons(html), ['queue-edit', 'queue-remove', 'queue-edit', 'queue-remove'], String(hold));
    assert.equal(html.match(/draggable="true"/g).length, 2, 'still reorders');
  }
  // It failed, or there is none: the buttons are back.
  assert.deepEqual(buttons(panel({ hold: 'failed' }, { elsewhere: true })), ['queue-resume', 'queue-send-now', 'queue-edit', 'queue-remove']);
  assert.deepEqual(buttons(panel({ running: true })), ['queue-steer', 'queue-send-now', 'queue-edit', 'queue-remove']);
  // Both panels are told, and the open one is drawn again once the start is known.
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  assert.equal(main.split('queuePanel({').length, 3);
  assert.match(main, /queuePanel\(\{[^\n]*starting: startingOn\(s\.id\)/);
  assert.match(main, /queuePanel\(\{[^\n]*starting: startingOn\(side\.id\)/);
  assert.match(main, /=> \{ if \(queueOf\(s\.id\)\.length && state\.sessionId === s\.id\) renderComposer\(\); return call<\{ sessionId: string; note\?: string \}>\('remote_start_task'/);
});

test('a queue control or editor that a redraw replaces restores focus cleanly', () => {
  // Editing row markup itself must be focusable (`tabindex`) so row fallback never drops to document.body.
  const editingHtml = panel({ editingId: 'q1' });
  assert.match(editingHtml, /<li class="queue-row editing" data-queue-id="q1" tabindex="(?:-1|0)">/);
  assert.match(panel(), /<li class="queue-row" data-queue-id="q1" draggable="false" tabindex="0"/);

  const { document: page, CSS: css } = globalThis;
  try {
    const escaped = [];
    globalThis.CSS = { escape: value => { escaped.push(value); return String(value).replace(/["\\]/g, '\\$&'); } };
    const body = {}, focused = [];
    // Strict focusable check: only controls or elements with an explicit tabindex can take focus.
    const node = (name, { focusable = true, ...extra } = {}) => ({
      isConnected: true,
      dataset: {},
      classList: { contains: () => false },
      focus() {
        if (!focusable) return;
        focused.push(name);
        globalThis.document.activeElement = this;
      },
      ...extra,
    });

    const redrawButton = (action, left, rowFocusable = true) => {
      escaped.length = 0;
      const row = node('row', { focusable: rowFocusable }), old = node('old', { dataset: { action } });
      old.closest = selector => selector === '.queue-panel' ? {} : { dataset: { queueId: 'q1' } };
      row.querySelector = selector => {
        const match = selector.match(/^button\[data-action="([^"]+)"\]:not\(:disabled\)$/);
        return match && left.includes(match[1]) ? node(`new ${action}`) : null;
      };
      const root = { contains: () => true, querySelector: () => row };
      globalThis.document = { body, activeElement: old };
      const restore = queueFocus(root);
      old.isConnected = false; globalThis.document.activeElement = body; focused.length = 0;
      restore();
      return { focused: [...focused], escaped: [...escaped] };
    };

    assert.deepEqual(redrawButton('queue-send-now', ['queue-edit']).focused, ['row']);
    const kept = redrawButton('queue-edit', ['queue-edit']);
    assert.deepEqual(kept.focused, ['new queue-edit']);
    assert.ok(kept.escaped.includes('queue-edit'), 'action selector uses CSS.escape');
    assert.deepEqual(redrawButton('queue-send-now', [], false).focused, [], 'non-focusable row would drop focus to body');

    // Editing `.queue-edit` restores focus, unsaved value, and selection range across redraws.
    let selection;
    const oldEdit = node('old-edit', {
      classList: { contains: name => name === 'queue-edit' },
      value: 'Unsaved edit text',
      selectionStart: 7,
      selectionEnd: 11,
      selectionDirection: 'forward',
      closest: selector => selector === '.queue-panel' ? {} : { dataset: { queueId: 'q1' } },
    });
    const newEdit = node('new-edit', {
      classList: { contains: name => name === 'queue-edit' },
      value: 'Then deploy it there',
      setSelectionRange(start, end, dir) { selection = [start, end, dir]; },
    });
    const editRow = node('editing-row', {
      focusable: true,
      querySelector: selector => selector === '.queue-edit' ? newEdit : null,
    });
    globalThis.document = { body, activeElement: oldEdit };
    const restoreEdit = queueFocus({ contains: () => true, querySelector: () => editRow });
    oldEdit.isConnected = false; globalThis.document.activeElement = body; focused.length = 0;
    restoreEdit();
    assert.deepEqual(focused, ['new-edit']);
    assert.equal(newEdit.value, 'Unsaved edit text');
    assert.deepEqual(selection, [7, 11, 'forward']);

    // If editing ended during the redraw (`.queue-edit` gone), focus falls back to the focusable row.
    const endedRow = node('row-after-edit', { focusable: true, querySelector: () => null });
    oldEdit.isConnected = true;
    globalThis.document = { body, activeElement: oldEdit };
    const restoreEnded = queueFocus({ contains: () => true, querySelector: () => endedRow });
    oldEdit.isConnected = false; globalThis.document.activeElement = body; focused.length = 0;
    restoreEnded();
    assert.deepEqual(focused, ['row-after-edit']);

    globalThis.document = { body, activeElement: { closest: () => null } };
    assert.equal(queueFocus({}), undefined, 'focus elsewhere is left alone');
  } finally { globalThis.document = page; globalThis.CSS = css; }
});

test('queue-resume is guarded against pending remote starts in message-queue-ops', () => {
  const ops = readFileSync(new URL('../src/message-queue-ops.ts', import.meta.url), 'utf8');
  assert.match(ops, /action === 'queue-steer' \|\| action === 'queue-send-now' \|\| action === 'queue-resume'/);
});

test('a stop the host confirmed replaces the text that said it was still tried, for that start only', async () => {
  let startId = '', seen = [];
  const frame = (reason, detail, extra = {}) => onRemoteStartProgress({ deviceId: 'd', startId, stage: 'error', detail, reason, fromReply: true, ...extra });
  const fail = async reason => {
    await trackRemoteStart('s', { deviceId: 'd', name: 'Studio' }, async id => { startId = id; throw new Error('gone'); }, undefined, start => seen.push(start.reason)).catch(() => undefined);
    frame(reason, 'It ended.', { fromReply: false });
  };
  const confirmed = 'Studio confirmed the stop. You can send it again.';
  await fail('may_have_run');
  assert.match(remoteStartStrip('s'), /Send again anyway/);
  frame('stop_confirmed', confirmed, { startId: 'another' });
  assert.match(words(remoteStartStrip('s')), /^It ended\./);
  frame('stop_confirmed', confirmed);
  assert.equal(words(remoteStartStrip('s')), `${confirmed} Retry`);
  assert.deepEqual(seen, ['may_have_run', 'stop_confirmed'], 'the draft hears it too, so its warning goes');
  await fail('not_saved');
  frame('stop_confirmed', confirmed);
  assert.match(words(remoteStartStrip('s')), /^It ended\./);
});
