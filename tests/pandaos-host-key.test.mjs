import test from 'node:test';
import assert from 'node:assert/strict';
import { register } from 'node:module';
register('data:text/javascript,' + encodeURIComponent(`export async function resolve(spec, ctx, next) {
  if (spec.endsWith('.svg?raw')) return next("data:text/javascript,export default %27%27", ctx);
  if (/^\\.\\.?\\//.test(spec) && !/\\.[cm]?[jt]s$/.test(spec)) { try { return await next(spec + '.ts', ctx); } catch {} }
  return next(spec, ctx);
}`));

/* The SSH host-key confirmation (src/pandaos-host-key.ts): a host-key stop starts a scan; only an unknown key the user
 * is looking at can be trusted; a changed or revoked key, or one ssh reported as changed, never can. A changed key the
 * native side offers to replace is replaced only after a second, explicit confirmation: the user types the end of its
 * fingerprint as the server prints it, which the native side checks against the scanned key. */
const { hostKeyStart, hostKeyNext, hostKeyHtml, hostKeyAnnouncement, splitKind, serverKeyFile, typedFingerprint, HOST_KEY_FOCUS, MIN_TYPED_FINGERPRINT } = await import('../src/pandaos-host-key.ts');

const icon = name => `<i data-icon="${name}"></i>`;
const FP = 'SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU';
const scan = (status, over = {}) => ({ status, scanId: status === 'unknown' ? 'scan1' : null, host: '[box.example]:2222', keyType: 'ED25519', algorithm: 'ssh-ed25519',
  fingerprint: FP, knownHostsFile: '~/.ssh/known_hosts', conflicts: status === 'changed' ? ['~/.ssh/known_hosts:3'] : [], removeCommand: 'ssh-keygen -R "[box.example]:2222"', ...over });
const run = (state, ...events) => events.reduce(hostKeyNext, state);
const replaceable = (over = {}) => scan('changed', { scanId: 'scan2', replaceable: true, replaceBlocker: null, ...over });

test('only host-key stops start the flow, and the kind prefix splits off', () => {
  assert.deepEqual(hostKeyStart('host_key_unknown: This computer has not seen the key.'), { step: 'scanning', reported: 'unknown' });
  assert.deepEqual(hostKeyStart('host_key_changed: The key is not the one saved.'), { step: 'scanning', reported: 'changed' });
  for (const text of ['relay_permission: no', 'ssh_missing: no', 'SSH could not open the tunnel: Host key verification failed.', '']) {
    assert.equal(hostKeyStart(text), undefined, text);
  }
  assert.deepEqual(splitKind('ssh_missing: Install it'), ['ssh_missing', 'Install it']);
  assert.deepEqual(splitKind('Plain text: with a colon'), [undefined, 'Plain text: with a colon']);
});

test('unknown key: scanning → confirm → trusting → trusted', () => {
  const start = hostKeyStart('host_key_unknown: x');
  const confirm = run(start, { type: 'scanned', scan: scan('unknown') });
  assert.equal(confirm.step, 'confirm');
  assert.equal(run(confirm, { type: 'trusted' }), confirm, 'nothing is trusted without the Trust click');
  const trusting = run(confirm, { type: 'trust' });
  assert.equal(trusting.step, 'trusting');
  assert.equal(run(trusting, { type: 'trust' }), trusting, 'a second click does nothing');
  assert.equal(run(trusting, { type: 'trusted' }).step, 'trusted');
});

test('a key that is already trusted goes straight to connecting again', () => {
  assert.equal(run(hostKeyStart('host_key_unknown: x'), { type: 'scanned', scan: scan('known') }).step, 'trusted');
});

test('a changed or revoked key is never trustable, even when ssh only said unknown or a later scan says unknown', () => {
  for (const status of ['changed', 'revoked']) {
    const changed = run(hostKeyStart('host_key_unknown: x'), { type: 'scanned', scan: scan(status) });
    assert.equal(changed.step, 'changed');
    assert.equal(run(changed, { type: 'trust' }), changed, 'Trust does nothing on a changed key');
  }
  // ssh reported a changed key: the flag sticks through Check again, whatever the scan says.
  let state = run(hostKeyStart('host_key_changed: x'), { type: 'scanned', scan: scan('unknown') });
  assert.equal(state.step, 'changed');
  state = run(state, { type: 'rescan' });
  assert.deepEqual(state, { step: 'scanning', reported: 'changed' });
  state = run(state, { type: 'scanned', scan: scan('unknown') }, { type: 'trust' });
  assert.equal(state.step, 'changed');
  // The native side refusing at trust time (the file changed meanwhile) also ends in the warning.
  const refused = run(hostKeyStart('host_key_unknown: x'), { type: 'scanned', scan: scan('unknown') }, { type: 'trust' },
    { type: 'trust-failed', message: 'host_key_changed: This computer already has a different SSH host key.' });
  assert.equal(refused.step, 'changed');
});

test('failures can be retried; an unknown key without a scan id cannot be trusted', () => {
  const failed = run(hostKeyStart('host_key_unknown: x'), { type: 'scan-failed', message: 'The server did not send its SSH host key in time.' });
  assert.deepEqual(failed, { step: 'failed', reported: 'unknown', message: 'The server did not send its SSH host key in time.' });
  assert.equal(run(failed, { type: 'rescan' }).step, 'scanning');
  assert.equal(run(hostKeyStart('host_key_unknown: x'), { type: 'scanned', scan: scan('unknown', { scanId: null }) }).step, 'failed');
  const trustFailed = run(hostKeyStart('host_key_unknown: x'), { type: 'scanned', scan: scan('unknown') }, { type: 'trust' },
    { type: 'trust-failed', message: 'Could not write ~/.ssh/known_hosts: read-only' });
  assert.deepEqual(trustFailed, { step: 'failed', reported: 'unknown', message: 'Could not write ~/.ssh/known_hosts: read-only' });
  assert.equal(run({ step: 'scanning', reported: 'unknown' }, { type: 'rescan' }).step, 'scanning');
});

test('the confirm step shows the fingerprint, says to compare it with the server console, and offers Trust', () => {
  const html = hostKeyHtml(run(hostKeyStart('host_key_unknown: x'), { type: 'scanned', scan: scan('unknown') }), icon);
  assert.match(html, /Check the server’s SSH key/);
  assert.ok(html.includes(FP));
  // The desktop menu first (no terminal needed), then the command.
  assert.match(html, /on the server, open its desktop menu <strong>PandaCode Connect › SSH host key fingerprint<\/strong> \(or run <code>panda-connect info<\/code>\) and compare the SSH host key fingerprint it shows with this one/);
  assert.match(html, /ssh-keygen -lf \/etc\/ssh\/ssh_host_ed25519_key\.pub/);
  // The fallback is for an older PandaOS without either; it never claims the relay being off hides the fingerprints.
  assert.match(html, /<p class="pandaos-relay-note" data-hostkey-fallback>On an older PandaOS without that menu entry or <code>panda-connect info<\/code>, run <code>ssh-keygen -lf \/etc\/ssh\/ssh_host_ed25519_key\.pub<\/code> on the server instead\./);
  assert.doesNotMatch(html, /relay is off/);
  assert.match(hostKeyAnnouncement(run(hostKeyStart('host_key_unknown: x'), { type: 'scanned', scan: scan('unknown') })), /its desktop menu PandaCode Connect › SSH host key fingerprint, or panda-connect info/);
  assert.match(html, /data-relay-act="hostkey-trust"/);
  assert.match(html, /role="group" aria-labelledby="pandaos-relay-hk-label"/);
  assert.match(html, /ED25519 key fingerprint/);
  assert.doesNotMatch(html, /accept-new/);
});

const TYPED = FP.slice(-MIN_TYPED_FINGERPRINT);

test('a replaceable changed key: Replace… asks for the end of the fingerprint, and only the second click replaces it', () => {
  const changed = run(hostKeyStart('host_key_changed: x'), { type: 'scanned', scan: replaceable() });
  assert.equal(changed.step, 'changed');
  assert.equal(run(changed, { type: 'replace', typed: TYPED }), changed, 'no replace straight from the warning');
  assert.equal(run(changed, { type: 'trust' }), changed, 'never Trust (adding beside the old key)');
  const review = run(changed, { type: 'review-replace' });
  assert.equal(review.step, 'replace-confirm');
  assert.deepEqual(run(review, { type: 'back' }), changed, 'Back returns to the warning');
  assert.equal(run(review, { type: 'rescan' }).step, 'scanning');
  const replacing = run(review, { type: 'replace', typed: ` ${TYPED} ` });
  assert.equal(replacing.step, 'replacing');
  assert.equal(replacing.typed, ` ${TYPED} `, 'what was typed goes to the native side, which compares it');
  assert.equal(run(replacing, { type: 'replace', typed: TYPED }), replacing, 'a second click does nothing');
  assert.equal(run(replacing, { type: 'replaced' }).step, 'trusted');
  // Refused natively (revoked, or the entry became uneditable): the warning again, without Replace, saying why.
  const refused = run(replacing, { type: 'replace-failed', message: 'host_key_changed: The saved key is in a system-wide file.' });
  assert.equal(refused.step, 'changed');
  assert.equal(refused.scan.replaceable, false);
  assert.equal(run(refused, { type: 'review-replace' }), refused);
  assert.match(hostKeyHtml(refused, icon), /PandaCode can’t replace it here: The saved key is in a system-wide file\./);
  assert.deepEqual(run(replacing, { type: 'replace-failed', message: 'Could not write ~/.ssh/known_hosts: read-only' }),
    { step: 'failed', reported: 'changed', message: 'Could not write ~/.ssh/known_hosts: read-only' });
  // Not offered without the native side's scan id, or for a revoked key.
  for (const s of [scan('changed'), scan('revoked', { scanId: 'x', replaceable: true }), replaceable({ scanId: null })]) {
    const state = run(hostKeyStart('host_key_changed: x'), { type: 'scanned', scan: s });
    assert.equal(run(state, { type: 'review-replace' }), state, JSON.stringify(s));
  }
});

test('fewer than 8 typed characters never reach the native side; a mismatch it reports asks to type again', () => {
  const review = run(hostKeyStart('host_key_changed: x'), { type: 'scanned', scan: replaceable() }, { type: 'review-replace' });
  for (const typed of ['', '   ', TYPED.slice(1), 'SHA256:', `SHA256: ${TYPED.slice(2)}`]) {
    const short = run(review, { type: 'replace', typed });
    assert.equal(short.step, 'replace-confirm', JSON.stringify(typed));
    assert.match(short.error, /at least the last 8 characters/);
    assert.equal(short.typed, typed, 'what was typed stays in the field');
  }
  assert.equal(typedFingerprint(' SHA256:+DiY 3wvv '), '+DiY3wvv');
  const html = hostKeyHtml(run(review, { type: 'replace', typed: 'abc' }), icon);
  assert.match(html, /<input type="text" id="pandaos-relay-hk-typed"[^>]*aria-invalid="true"[^>]*value="abc"/);
  assert.match(html, /data-hostkey-typed-error>Type at least the last 8 characters/);
  assert.equal(HOST_KEY_FOCUS['replace-confirm'], '#pandaos-relay-hk-typed');
  // The native side compared it with the scanned key: not its end.
  const replacing = run(review, { type: 'replace', typed: 'ZZZZZZZZ' });
  const mismatch = run(replacing, { type: 'replace-failed', message: 'host_key_mismatch: That is not the end of the key the server sent.' });
  assert.equal(mismatch.step, 'replace-confirm');
  assert.equal(mismatch.error, 'That is not the end of the key the server sent.');
  assert.equal(mismatch.typed, 'ZZZZZZZZ');
  assert.equal(mismatch.scan.scanId, 'scan2', 'the scan stays valid to type again');
  assert.equal(hostKeyAnnouncement(mismatch), 'That is not the end of the key the server sent.');
  assert.equal(run(mismatch, { type: 'replace', typed: TYPED }).step, 'replacing');
});

test('the replaceable warning has no terminal step; the confirm step asks to type the fingerprint from the server and names the backup', () => {
  const changed = run(hostKeyStart('host_key_changed: x'), { type: 'scanned', scan: replaceable() });
  const html = hostKeyHtml(changed, icon);
  assert.match(html, /role="alert"/);
  assert.match(html, /data-relay-act="hostkey-review-replace"/);
  assert.doesNotMatch(html, /ssh-keygen -R|terminal|hostkey-trust/);
  assert.match(html, /replaces the saved key only after you confirm/);
  assert.match(hostKeyAnnouncement(changed), /^Warning: .*Compare the new fingerprint/);
  const confirm = hostKeyHtml(run(changed, { type: 'review-replace' }), icon);
  assert.match(confirm, /Replace the saved SSH key\?/);
  assert.ok(!confirm.includes(FP), 'the fingerprint is read on the server, not copied from here');
  assert.match(confirm, /<label for="pandaos-relay-hk-typed">End of the ED25519 fingerprint from panda-connect info<\/label>/);
  assert.match(confirm, /last 8 or more characters/);
  assert.match(hostKeyAnnouncement(run(changed, { type: 'review-replace' })), /type the last 8 or more characters of the ED25519 fingerprint panda-connect info prints/);
  assert.match(confirm, /data-relay-act="hostkey-replace"/);
  assert.match(confirm, /data-relay-act="hostkey-back"/);
  assert.match(confirm, /keeps the previous file as <code>~\/\.ssh\/known_hosts\.old<\/code>/);
  assert.match(confirm, /~\/\.ssh\/known_hosts:3/);
  assert.doesNotMatch(confirm, /accept-new/);
  const busy = hostKeyHtml(run(changed, { type: 'review-replace' }, { type: 'replace', typed: TYPED }), icon);
  assert.match(busy, /Replacing…/);
  assert.match(busy, /aria-busy="true"/);
});

test('a changed key PandaCode cannot replace is an alert with the reason, manual steps and no Trust or Replace button', () => {
  const html = hostKeyHtml(run(hostKeyStart('host_key_changed: x'), { type: 'scanned', scan: scan('changed', { replaceBlocker: 'The saved key is in a system-wide file (/etc/ssh/ssh_known_hosts:4).' }) }), icon);
  assert.match(html, /role="alert"/);
  assert.match(html, /The server’s SSH key has changed/);
  assert.match(html, /PandaCode can’t replace it here: The saved key is in a system-wide file/);
  assert.doesNotMatch(html, /hostkey-review-replace/);
  assert.ok(html.includes('ssh-keygen -R &quot;[box.example]:2222&quot;'));
  assert.ok(html.includes('~/.ssh/known_hosts:3'));
  assert.doesNotMatch(html, /hostkey-trust/);
  assert.match(html, /data-relay-act="hostkey-rescan"/);
  assert.match(hostKeyAnnouncement({ step: 'changed', reported: 'changed' }), /^Warning/);
});

test('values are escaped and each step has a focus target', () => {
  const html = hostKeyHtml({ step: 'confirm', reported: 'unknown', scan: scan('unknown', { host: '<img src=x>' }) }, icon);
  assert.ok(!html.includes('<img src=x>') && html.includes('&lt;img src=x&gt;'));
  assert.match(hostKeyHtml({ step: 'failed', reported: 'unknown', message: '<b>' }, icon), /&lt;b&gt;.*[\s\S]*role="alert"|role="alert"[\s\S]*&lt;b&gt;/);
  for (const step of ['scanning', 'confirm', 'trusting', 'trusted', 'changed', 'replace-confirm', 'replacing', 'failed']) assert.ok(HOST_KEY_FOCUS[step], step);
  assert.equal(serverKeyFile('RSA'), '/etc/ssh/ssh_host_rsa_key.pub');
  assert.equal(serverKeyFile('ECDSA'), '/etc/ssh/ssh_host_ecdsa_key.pub');
});

test('from Set up this server, the confirm step reads Trust and continue; while connecting, Trust and connect', () => {
  const state = { step: 'confirm', reported: 'unknown', scan: scan('unknown') };
  const connect = hostKeyHtml(state, icon);
  assert.match(connect, /data-relay-act="hostkey-trust">Trust and connect</);
  assert.match(connect, /and connects\.<\/p>/);
  const setup = hostKeyHtml(state, icon, 'setup');
  assert.match(setup, /data-relay-act="hostkey-trust">Trust and continue</);
  assert.match(setup, /and continues setting up the server\.<\/p>/);
  assert.doesNotMatch(setup, /Trust and connect|and connects\./);
  assert.match(hostKeyHtml({ step: 'trusted', reported: 'unknown', scan: scan('unknown') }, icon, 'setup'), /Continuing the setup…/);
});
