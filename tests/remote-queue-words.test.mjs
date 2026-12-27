import test from 'node:test';
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';

/* What the window says about a queue meant for another computer (src/message-queue.ts) and about a stop its host
 * confirmed after the user took the prompt back (src/remote-progress.ts). */
globalThis.document = { addEventListener() {}, querySelector: () => null };
const hooks = registerHooks({
  resolve: (name, context, next) => next(/^\.\.?\/[\w/-]+$/.test(name) ? `${name}.ts` : name, context),
  load(url, context, next) {
    if (url.endsWith('/bridge.ts')) return { format: 'module', source: 'export const subscribe = async () => () => {}, call = async () => null, webMode = false;', shortCircuit: true };
    if (url.endsWith('/dom.ts')) return { format: 'module', source: 'export const escape = x => String(x), icon = name => `<svg data-icon="${name}"></svg>`;', shortCircuit: true };
    if (url.endsWith('/app-mentions.ts')) return { format: 'module', source: 'export const unattendedMarks = () => undefined;', shortCircuit: true };
    return next(url, context);
  },
});
const { queuePanel, HOLD_LABEL } = await import('../src/message-queue.ts');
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
