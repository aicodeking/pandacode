import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { register } from 'node:module';
// The modules import siblings without an extension, as Vite resolves them: let Node do the same.
register('data:text/javascript,' + encodeURIComponent(`export async function resolve(spec, ctx, next) {
  if (spec.endsWith('.svg?raw')) return next("data:text/javascript,export default %27%27", ctx);
  if (/^\\.\\.?\\//.test(spec) && !/\\.[cm]?[jt]s$/.test(spec)) { try { return await next(spec + '.ts', ctx); } catch {} }
  return next(spec, ctx);
}`));

/* Connect to PandaOS card (src/pandaos-connect-relay-markup.ts): always usable (the start call refuses anything that is
 * not a PandaOS relay with a clear error), the waiting step shows this computer's key fingerprint to match on the approval
 * page, and every failure the native side reports maps to a hint the user can act on, never to relay command-line flags. */
const { relayCardHtml, classifyFailure, confirmHtml, doneHtml, emptyForm, errorHtml, grantCommand, keyFingerprintText, waitingHtml, waitingTitle, approvalText, SELF_RELAY, SSH_KEY_DOCS, SELF_RELAY_DOCS, CUSTOM_BUILDS_DOCS, PANDAOS_DOCS, PANDAOS_DOCS_REF, APPROVE_MENU, PAIR_COMMAND } = await import('../src/pandaos-connect-relay-markup.ts');
/** A literal for a RegExp. */
const reText = text => text.replace(/[.*+?^${}()|[\]\\/]/g, '\\$&');

/** The error strings the native side reports, read from the Rust source (`const NAME: &str = "…";`), so a reworded
 * error there fails here instead of silently falling through to "Couldn’t connect". */
function rustConsts(path) {
  const source = readFileSync(new URL(path, import.meta.url), 'utf8');
  const found = new Map();
  for (const [, name, value] of source.matchAll(/const ([A-Z_]+): &str = "((?:[^"\\]|\\.)*)";/g)) found.set(name, value.replace(/\\(.)/g, '$1'));
  return name => { assert.ok(found.has(name), `${path} defines ${name}`); return found.get(name); };
}
const auth = rustConsts('../src-tauri/src/remote/auth.rs');
const relayConnect = rustConsts('../src-tauri/src/remote/relay_connect.rs');

const icon = name => `<i data-icon="${name}"></i>`;
const status = (over = {}) => ({ configured: true, signedIn: false, relay: { kind: 'connect', name: 'PandaCode Connect', via: 'https', address: null }, ...over });
const onPandaOs = status({ signedIn: true, relay: { kind: 'pandaos', name: 'box', via: 'ssh', address: 'panda@box:22' } });
const openButton = html => html.match(/<button[^>]*data-relay-act="open"[^>]*>/)?.[0] ?? '';

test('the card is always usable, with an informational relay = "self" note and no "newer release" block', () => {
  for (const current of [undefined, status(), onPandaOs]) {
    const html = relayCardHtml(current, icon);
    assert.doesNotMatch(openButton(html), /disabled|aria-describedby/);
    assert.doesNotMatch(html, /Needs a newer PandaOS release|data-relay-gated|pandaos-relay-gate/);
    // Plainly first: until a published release supports it, the server needs a build with relay support (linked docs).
    assert.match(html, /<strong>No published release supports this yet:<\/strong> your server needs a PandaOS revision with relay support \(released PandaOS fails the rebuild\) and a PandaCode build with relay support\./);
    assert.match(html, new RegExp(`<a href="${reText(PANDAOS_DOCS)}#custom-builds-today" data-relay-act="builds"[^>]*>Which builds work</a>`));
    assert.ok(html.indexOf('pandaos-relay-builds') < html.indexOf('pandaos-relay-requires'), 'before the technical requirements');
    assert.ok(html.includes(`The server needs PandaOS with <code>${SELF_RELAY}</code> in its configuration and a PandaCode package on the server whose <code>pandacode serve</code> supports <code>--device-json</code> and <code>--relay-token-file</code> (the relay signs the server’s own host in with them).`));
    assert.doesNotMatch(html, /newer than|first release after|0\.3\.\d+/, 'the requirement is named by capability, not by a release number');
    assert.doesNotMatch(html, /0\.3\.143/, 'no published release is 0.3.143');
  }
  assert.equal(SELF_RELAY, 'services.pandacode-host.relay = "self"');
  assert.match(openButton(relayCardHtml(onPandaOs, icon)), /data-relay-act="open"/);
  assert.match(relayCardHtml(onPandaOs, icon), /Connect to another PandaOS/);
  // A build without PandaCode Connect settings (configured: false) still connects: the start needs only the typed address.
  const unconfigured = relayCardHtml(status({ configured: false }), icon);
  assert.doesNotMatch(openButton(unconfigured), /disabled/);
  assert.doesNotMatch(unconfigured, /Remote access is not configured/);
  assert.match(unconfigured, /connecting to PandaOS doesn’t need it/);
});

test('the card says PandaCode Connect is off when signed out, as the page header does, and names the sign-in only when signed in', () => {
  const state = html => html.match(/<p class="pandaos-relay-state" data-relay-state="([a-z]+)">(.*?)<\/p>/)?.slice(1) ?? [];
  assert.deepEqual(state(relayCardHtml(status(), icon)), ['off', 'PandaCode Connect is off (not signed in). Pair this computer with your PandaOS server’s own relay.']);
  assert.deepEqual(state(relayCardHtml(status({ signedIn: true }), icon)), ['connect', 'Using PandaCode Connect (GitHub sign-in)']);
  assert.doesNotMatch(relayCardHtml(status(), icon), /Using PandaCode Connect/);
  assert.equal(state(relayCardHtml(onPandaOs, icon))[0], 'pandaos');
});

test('keyFingerprintText groups a device key as the approval page does (upper-case hex, groups of four)', () => {
  assert.equal(keyFingerprintText('3fa91c07d2b64e58a1e07c94b25d3f66'), '3FA9 1C07 D2B6 4E58 A1E0 7C94 B25D 3F66');
  assert.equal(keyFingerprintText('3FA9 1C07 D2B6 4E58 A1E0 7C94 B25D 3F66'), '3FA9 1C07 D2B6 4E58 A1E0 7C94 B25D 3F66');
  for (const bad of [undefined, '', 'not hex', '<b>3fa9</b>', '3fa9']) assert.equal(keyFingerprintText(bad), '', String(bad));
});

const pairing = (over = {}) => ({ requestId: 'r', url: 'http://127.0.0.1:47123/connect?request=r', expiresIn: 600, name: 'box', via: 'ssh', opened: true,
  relayId: '0123456789abcdef0123456789abcdef', fingerprint: '3F2A 91C0 7B44 E5D8 0A6C 1F93 B27E 4D05', deviceFingerprint: 'AB12 CD34 EF56 7890 AB12 CD34 EF56 7890', ...over });

test('the waiting step asks to match this computer’s device name and Key fingerprint; the relay ID is for information only', () => {
  const html = waitingHtml('waiting', pairing({ deviceName: 'Work <Mac>' }), Date.now() + 600_000, icon);
  assert.match(html, /<p id="pandaos-relay-fp-label">This computer<\/p>/);
  assert.match(html, /<dt>Device<\/dt><dd data-relay-device-name>Work &lt;Mac&gt;<\/dd><dt>Key fingerprint<\/dt><dd><code class="pandaos-relay-fp" data-relay-key-fingerprint>AB12 CD34 EF56 7890 AB12 CD34 EF56 7890<\/code><\/dd>/);
  assert.match(html, /Approve only if the page shows this device name and key fingerprint\. If either differs, choose Cancel\./);
  // No name in the reply: remote_status's device name; none at all: the fingerprint alone.
  assert.match(waitingHtml('waiting', pairing(), 0, icon, { name: 'This Mac' }), /data-relay-device-name>This Mac</);
  const unnamed = waitingHtml('waiting', pairing(), 0, icon);
  assert.doesNotMatch(unnamed, /data-relay-device-name/);
  assert.match(unnamed, /Approve only if the page shows this key fingerprint\. If it differs, choose Cancel\./);
  assert.match(html, /Relay ID \(for information\)<\/span> <code data-relay-id>3F2A 91C0 7B44 E5D8 0A6C 1F93 B27E 4D05<\/code>/);
  assert.doesNotMatch(html, /Relay fingerprint|same relay fingerprint/);
  // No deviceFingerprint in the reply: remote_status's device fingerprint, grouped.
  const fallback = waitingHtml('waiting', pairing({ deviceFingerprint: undefined }), 0, icon, { fingerprint: '3fa91c07d2b64e58a1e07c94b25d3f66' });
  assert.match(fallback, /data-relay-key-fingerprint>3FA9 1C07 D2B6 4E58 A1E0 7C94 B25D 3F66</);
  assert.doesNotMatch(waitingHtml('waiting', pairing({ deviceFingerprint: undefined }), 0, icon), /Key fingerprint/, 'no key known: nothing to match, never a blank value');
  for (const start of [pairing({ codeless: true, confirmation: 'K7Q-4XM' }), pairing({ codeless: false }), pairing({ via: 'https' })]) {
    assert.match(approvalText(start), /approve only if (the page|it) shows this computer’s device name and key fingerprint\.$/);
  }
});

test('the waiting heading says what to do: approve in the opened browser, or open the page', () => {
  assert.equal(waitingTitle(pairing()), 'Approve in your browser');
  assert.equal(waitingTitle(pairing({ opened: false })), 'Open the approval page');
  assert.match(waitingHtml('waiting', pairing(), 0, icon), /<h3 id="pandaos-relay-wait-title" tabindex="-1">Approve in your browser<\/h3>/);
  const manual = waitingHtml('waiting', pairing({ opened: false }), 0, icon);
  assert.match(manual, /<h3 id="pandaos-relay-wait-title" tabindex="-1">Open the approval page<\/h3>/);
  assert.match(manual, /Your browser didn’t open/);
  const tab = waitingHtml('waiting', pairing({ opened: false, openInTab: true }), 0, icon);
  assert.match(tab, /Open the approval page in this browser:/, 'a remote tab is not told its browser failed');
  assert.doesNotMatch(tab, /didn’t open/);
  assert.doesNotMatch(manual, /Opening your browser/);
  assert.match(waitingHtml('starting', undefined, 0, icon), />Checking the relay…</);
});

test('ssh_missing asks to install the OpenSSH client (Windows: Optional features), and the kind is never shown', () => {
  const failure = classifyFailure('ssh_missing: Connecting over SSH needs the ssh command, which was not found.', 'ssh');
  assert.equal(failure.kind, 'ssh-missing');
  assert.match(failure.hint, /Install the OpenSSH client/);
  assert.match(failure.hint, /Windows: Settings → Optional features/);
  assert.doesNotMatch(failure.detail, /ssh_missing/);
});

test('relay_permission says sign in as panda first, then connectUsers in extra.nix, and where to look on the server', () => {
  const failure = classifyFailure('relay_permission: SSH signed in, but this user may not use the PandaOS relay.', 'ssh');
  assert.equal(failure.kind, 'permission');
  assert.match(failure.hint, /^Sign in as the default user panda \(it may use the relay\)\. /);
  assert.match(failure.hint, /add it to services\.panda-relay\.connectUsers in \/etc\/pandaos\/extra\.nix on the server and rebuild/);
  assert.ok(failure.hint.indexOf('panda (') < failure.hint.indexOf('connectUsers'), 'panda comes first, connectUsers is the alternative');
  assert.match(failure.hint, /systemctl status panda-relay/);
  assert.match(failure.hint, /journalctl -u panda-relay/);
  assert.doesNotMatch(failure.detail, /relay_permission/);
});

test('an SSH sign-in failure links to the docs on adding an SSH key to the server', () => {
  const failure = classifyFailure('SSH could not open the tunnel: panda@box: Permission denied (publickey).', 'ssh');
  assert.equal(failure.kind, 'login');
  assert.deepEqual(failure.learnMore, { href: SSH_KEY_DOCS, label: 'Learn how to add an SSH key to the server' });
  assert.equal(SSH_KEY_DOCS, `${PANDAOS_DOCS}#add-an-ssh-key`);
  const html = errorHtml(failure, icon);
  assert.ok(html.includes(`href="${PANDAOS_DOCS}#add-an-ssh-key"`));
});

test('every docs link the card and its errors use shares one base and lands on an anchor in docs/pandaos.md', () => {
  const docs = readFileSync(new URL('../docs/pandaos.md', import.meta.url), 'utf8');
  // GitHub's heading anchors: lower-case, punctuation dropped, spaces to dashes.
  const anchors = new Set([...docs.matchAll(/^#+ (.+)$/gm)].map(([, title]) => title.trim().toLowerCase().replace(/[^\w\s-]/g, '').replace(/\s/g, '-')));
  for (const [, id] of docs.matchAll(/<a id="([^"]+)"><\/a>/g)) anchors.add(id);
  // The docs are new in this change: the links name its branch until it merges, then main (one constant to switch).
  assert.ok(['main', 'pandacode/pandaos-connect'].includes(PANDAOS_DOCS_REF), PANDAOS_DOCS_REF);
  assert.equal(PANDAOS_DOCS, `https://github.com/aicodeking/pandacode/blob/${PANDAOS_DOCS_REF}/docs/pandaos.md`);
  for (const href of [SSH_KEY_DOCS, SELF_RELAY_DOCS, CUSTOM_BUILDS_DOCS]) {
    const [base, anchor] = href.split('#');
    assert.equal(base, PANDAOS_DOCS, href);
    assert.ok(anchors.has(anchor), `docs/pandaos.md has #${anchor}`);
  }
  const markup = readFileSync(new URL('../src/pandaos-connect-relay-markup.ts', import.meta.url), 'utf8');
  assert.equal(markup.match(/https:\/\/github\.com\/aicodeking\/pandacode\//g)?.length, 1, 'one docs base constant');
});

test('the docs anchor the SSH sign-in error links to exists, and the menu path matches the server', () => {
  const docs = readFileSync(new URL('../docs/pandaos.md', import.meta.url), 'utf8');
  assert.match(docs, /<a id="add-an-ssh-key"><\/a>\*\*Give this computer an SSH key the server accepts\*\*/);
  assert.equal(APPROVE_MENU, 'PandaCode Connect › Own relay: connect a device › Approve a request');
  assert.doesNotMatch(docs, /\*\*PandaCode Connect › Approve a request\*\*/);
  assert.equal(PAIR_COMMAND, 'sudo panda-connect approve');
});

test('every failure maps to its own hint; a bare "ssh" no longer means unreachable; no relay flags reach the user', () => {
  const cases = [
    [auth('PAIR_GONE'), 'ssh', 'expired', /approve this computer/],
    ['That address is not a PandaOS relay.', 'url', 'not-relay', /journalctl -u panda-relay/],
    ['SSH signed in, but the server has no PandaOS relay id at /run/panda-relay/relay-id. Check that it runs its own relay.', 'ssh', 'not-relay', /systemctl status panda-relay/],
    ['SSH signed in, but the PandaOS relay did not answer on /run/panda-relay/tunnel.sock.', 'ssh', 'not-relay', /Advanced/],
    ['SSH could not open the tunnel: panda@box: Permission denied (publickey). Check that ssh signs in to the server with your key, without a password prompt.', 'ssh', 'login', /authorized keys/],
    ['SSH could not open the tunnel: ssh: connect to host box port 22: Connection refused.', 'ssh', 'unreachable', /host and port/],
    ['SSH could not open the tunnel: ssh: Could not resolve hostname box: nodename nor servname provided.', 'ssh', 'unreachable', /host and port/],
    ['The SSH connection to the server timed out.', 'ssh', 'unreachable', /network/],
    [auth('UNREACHABLE'), 'url', 'unreachable', /address and your network/],
    [auth('PAIR_REFUSED'), 'url', 'denied', /approve/],
    [auth('PAIR_DENIED'), 'ssh', 'denied', /didn’t match, don’t retry; check you’re connecting to the right server/],
    [auth('DEVICE_LIMIT'), 'url', 'other', /lets a device remove only itself, so remove one you no longer use on the server: run sudo panda-connect revoke <device-id> there \(ids: sudo panda-connect devices\), or use its desktop menu PandaCode Connect › Own relay: connect a device › Revoke device\./],
    // The page's own wording for a stopped and a withdrawn request (relay/selfhost page.ts failedPage, cancelledPage).
    [auth('PAIR_FAILED'), 'url', 'too-many-codes', /sudo panda-connect approve <request id>/],
    [auth('PAIR_CANCELLED'), 'url', 'cancelled', /nothing was connected/],
    // This attempt ended here (Cancel, a newer start, a reset): not "Couldn’t connect".
    [relayConnect('CANCELLED'), 'ssh', 'cancelled', /nothing was connected/],
    [relayConnect('CANCELLED'), 'url', 'cancelled', /Try again/],
    // A cancelled switch whose rollback could not save the old token: signed out, even when the file error says "Permission denied (".
    [`${relayConnect('ROLLBACK_UNSAVED')} (Could not save PandaCode Connect secrets: Permission denied (os error 13))`, 'ssh', 'other', /Sign in again in Settings → Remote access/],
    [`${auth('ALREADY_REGISTERED')} On the server, run \`sudo panda-connect revoke 0b5c…\`, then connect again.`, 'ssh', 'registered', /sudo panda-connect revoke/],
    ['Could not start ssh: permission denied', 'ssh', 'other', /Check the details/],
    ['The relay returned an unexpected sign-in token.', 'ssh', 'other', /Check the details/],
  ];
  for (const [text, via, kind, hint] of cases) {
    const failure = classifyFailure(text, via);
    assert.equal(failure.kind, kind, text);
    assert.match(failure.hint, hint, text);
    for (const field of [failure.title, failure.hint]) assert.doesNotMatch(field, /--[a-z]/, `${text}: no command-line flags`);
  }
  // Each has its own title, matching the approval page: never folded into "expired or declined".
  assert.equal(classifyFailure(auth('PAIR_FAILED'), 'url').title, 'Too many wrong codes');
  assert.equal(classifyFailure(auth('PAIR_CANCELLED'), 'url').title, 'The pairing request was cancelled');
  assert.equal(classifyFailure(relayConnect('CANCELLED'), 'url').title, 'Connecting was cancelled');
  // Over HTTPS every hint that asks for an approval names the server-side ways (command or desktop menu); SSH approves in the browser.
  for (const text of [auth('PAIR_GONE'), auth('PAIR_REFUSED'), auth('PAIR_FAILED')]) {
    assert.match(classifyFailure(text, 'url').hint, /PandaCode Connect › Own relay: connect a device › Approve a request/, text);
    assert.match(classifyFailure(text, 'url').hint, /sudo panda-connect approve </, text);
    assert.doesNotMatch(classifyFailure(text, 'url').hint, /approve-code/, text);
    assert.doesNotMatch(classifyFailure(text, 'ssh').hint, /panda-connect approve|Approve a request/, text);
  }
  // "Not ready" covers a relay that was never turned on, and links to the docs on turning it on.
  const notReady = classifyFailure('SSH signed in, but the PandaOS relay did not answer on /run/panda-relay/tunnel.sock.', 'ssh');
  assert.match(notReady.hint, /may not run its own relay yet: turn it on from its desktop menu PandaCode Connect › Turn on own relay, or run sudo panda-connect own-relay on there \(or add services\.pandacode-host\.relay = "self" to its configuration and rebuild\)/);
  assert.doesNotMatch(notReady.hint, /why it stopped/);
  assert.equal(notReady.learnMore?.href, `${PANDAOS_DOCS}#turning-on-the-servers-own-relay`);
  // Mentioning ssh is not a network failure any more.
  assert.notEqual(classifyFailure('ssh exited before the relay answered: unexpected reply', 'ssh').kind, 'unreachable');
});

test('a relay timeout is a timeout over HTTPS and SSH, never "the relay isn’t ready for SSH"', () => {
  // auth.rs TIMED_OUT, as the approval wait reports it, and as relay_info reports it (with its question appended).
  for (const text of [auth('TIMED_OUT'), `${auth('TIMED_OUT')} Is the PandaOS relay running at that address?`]) {
    const https = classifyFailure(text, 'url');
    assert.equal(https.kind, 'unreachable', text);
    assert.equal(https.title, 'The relay didn’t answer in time');
    assert.doesNotMatch(`${https.title} ${https.hint}`, /SSH|own-relay|Advanced/, 'nothing about SSH setup over HTTPS');
    assert.equal(https.learnMore, undefined);
    assert.equal(classifyFailure(text, 'ssh').title, 'The relay didn’t answer in time');
  }
  // SSH's "no relay at the socket" keeps its own kind.
  assert.equal(classifyFailure('SSH signed in, but the PandaOS relay did not answer on /run/panda-relay/tunnel.sock. Check that the relay is running on the server.', 'ssh').title, 'The server’s relay isn’t ready for SSH');
});

test('the confirm step points to Settings → Connections → Remote access', () => {
  const html = confirmHtml({ ...emptyForm(), host: 'box.example', user: 'panda' }, status());
  assert.match(html, /Settings → Connections → Remote access/);
});

const SERVER = { id: '0b5c0000-0000-4000-8000-0000000000aa', name: 'pandaos-box' };
const done = (over = {}, start = pairing(), canRunOn = true, grant = '') => doneHtml({ ...onPandaOs, device: { id: '3f2a9c1e-0000-4000-8000-000000000001', name: 'Laptop', fingerprint: 'ab' }, ...over }, start, icon, canRunOn, grant);

test('the done step after root approved with --grant control: follow and steer; Run on only once it has Full; nothing to run for Control', () => {
  const html = done({ serverHost: { ...SERVER, granted: true } }, pairing({ codeless: true, confirmation: 'K7Q-4XM' }));
  assert.match(html, /<h4>Next: follow and steer pandaos-box’s tasks<\/h4>/);
  assert.match(html, /gave this computer Control when it was approved on the server/);
  // Control cannot start tasks (grants.rs: task.start is Full only): Run on is named only for once it has Full.
  assert.match(html, /<p data-relay-run-on>Once it has Full, choose <strong>pandaos-box<\/strong> under <strong>Run on<\/strong> \(the computer menu of a new task\) to start a task there\.<\/p>/);
  assert.doesNotMatch(html, /To use it, choose/);
  assert.ok(html.indexOf('data-relay-full') < html.indexOf('data-relay-run-on'), 'how to give Full comes before Run on');
  assert.match(html, /<button type="button" class="secondary-button pandaos-relay-run-on" data-relay-act="run-on">Choose pandaos-box under Run on<\/button>/);
  // Control follows and steers; starting tasks needs Full: the desktop menu first, then the command with a copy button.
  assert.match(html, /it can follow and steer the server’s existing tasks and answer their approvals, but it can’t start new tasks there\./);
  assert.match(html, /<p data-relay-full>To start new tasks there, give this computer <strong>Full<\/strong>: on the server, open its desktop menu <strong>PandaCode Connect › Change device access<\/strong>, pick this computer and choose <strong>Full<\/strong>, or run<\/p>/);
  assert.match(html, /<div class="pandaos-relay-cmd"><code class="pandaos-relay-command" data-relay-grant-command>sudo panda-connect grant 3f2a9c1e-0000-4000-8000-000000000001 full<\/code><button type="button" class="secondary-button pandaos-relay-copy" data-relay-act="copy" data-relay-copy="sudo panda-connect grant 3f2a9c1e-0000-4000-8000-000000000001 full" aria-label="Copy the grant Full command"><span>Copy<\/span><\/button><\/div>/);
  assert.ok(html.indexOf('Change device access') < html.indexOf('data-relay-grant-command'), 'menu route first');
  assert.doesNotMatch(html, /server is ready|grant 3f2a9c1e-0000-4000-8000-000000000001 control|Open the server once/);
  // An app that cannot choose a computer from here names it without the button.
  assert.doesNotMatch(done({ serverHost: { ...SERVER, granted: true } }, pairing({ codeless: true }), false), /data-relay-act="run-on"/);
});

test('the done step after a codeless approval over SSH, with Grant Control: grant first, then Full, then Run on', () => {
  const html = done({ serverHost: { ...SERVER, granted: false } }, pairing({ codeless: true, confirmation: 'K7Q-4XM' }), true, '<div class="pandaos-relay-next pandaos-setup-grant" data-setup-grant="idle">PANEL</div>');
  assert.match(html, /<h4>Next: grant this computer access on the server<\/h4>/);
  const at = text => html.indexOf(text);
  assert.ok(at('data-relay-grant-first') < at('PANEL') && at('PANEL') < at('data-relay-full') && at('data-relay-full') < at('data-relay-run-on'), 'grant, Full, then Run on');
  assert.equal(html.split('PANEL').length, 2, 'the panel shows once, inside the steps');
  assert.doesNotMatch(html, /Next: open the server|First choose/, 'opening the server first is Grant Control’s own job now');
  assert.match(html, /<p data-relay-run-on>Once it has Full, choose <strong>pandaos-box<\/strong> under <strong>Run on<\/strong>/);
});

test('the done step after a codeless approval without the Grant Control panel: open the server from here first, then grant it there', () => {
  const id = '3f2a9c1e-0000-4000-8000-000000000001';
  const html = done({ serverHost: { ...SERVER, granted: false } }, pairing({ codeless: true, confirmation: 'K7Q-4XM' }));
  assert.match(html, /<h4>Next: open the server, then grant this computer there<\/h4>/);
  // The server grants only a device it has seen with its key (grants/admin.rs), so opening it comes first.
  assert.match(html, /<li>First choose <strong>pandaos-box<\/strong> under <strong>Run on<\/strong>[^<]*\. The server then lists this computer as waiting for approval: it can grant only a device that has opened it\.<p><button[^>]*data-relay-act="run-on"/);
  assert.match(html, /<li>Then, on the server, grant this computer access/);
  assert.ok(html.indexOf('<li>First choose') < html.indexOf('<li>Then, on the server, grant'));
  assert.match(html, /PandaCode Connect › Change device access/);
  assert.match(html, /Control lets this computer follow and steer the server’s existing tasks and answer their approvals; starting new tasks there needs Full\./);
  assert.ok(html.includes(`sudo panda-connect grant ${id} full`));
  assert.match(html, /data-relay-act="copy" data-relay-copy="sudo panda-connect grant [^"]+ full" aria-label="Copy the grant Full command"/);
  assert.ok(html.includes(`<code data-relay-device-id>${id}</code>`));
  assert.doesNotMatch(html, /<\/p><p><button/, 'the button is never spliced into an open sentence');
  assert.doesNotMatch(html, /Open the server once/);
  // No host named (an older relay, or none enrolled): the relay's name, no button. Unknown id: an escaped placeholder.
  const unknown = doneHtml(undefined, pairing({ codeless: true }), icon, true);
  assert.equal(grantCommand(undefined), 'sudo panda-connect grant <device-id> full');
  assert.equal(grantCommand('d1', 'control'), 'sudo panda-connect grant d1 control');
  assert.ok(unknown.includes('sudo panda-connect grant &lt;device-id&gt; full'));
  assert.doesNotMatch(unknown, /data-relay-device-id|data-relay-act="run-on"/);
  assert.match(unknown, /First choose <strong>box<\/strong> under <strong>Run on<\/strong>/);
});

test('the done step after a code (https, or SSH without the secret): approve grants Control once the server is reached, while it waits', () => {
  const id = '3f2a9c1e-0000-4000-8000-000000000002';
  for (const via of ['https', 'ssh']) {
    const https = status({ signedIn: true, relay: { kind: 'pandaos', name: 'relay.example.com', via, address: 'x' }, device: { id, name: 'Laptop', fingerprint: 'ab' }, serverHost: { ...SERVER, granted: false } });
    const html = doneHtml(https, pairing({ via, codeless: false }), icon, true);
    assert.match(html, /<h4>Next: check this computer’s access on the server<\/h4>/);
    // Run on only once it has Full, after how to give it; Full at approval is named with its explicit flag.
    assert.match(html, /<p data-relay-run-on>Once it has Full, choose <strong>pandaos-box<\/strong> under <strong>Run on<\/strong>/);
    assert.ok(html.indexOf('data-relay-full') < html.indexOf('data-relay-run-on'));
    assert.match(html, /Approving with <code>sudo panda-connect approve &lt;request id&gt; --grant full<\/code> instead gives Full right away\./);
    // Only if `approve` is still waiting in the server's terminal and Control was chosen; never "nothing else to do".
    assert.match(html, /If you approved with <code>sudo panda-connect approve<\/code> \(or the desktop menu’s Approve a request\) and Control \(<code>--grant control<\/code>\), it grants this computer Control when it first reaches the server, but only while that command is still waiting in the server’s terminal \(about 15 minutes\)\./);
    assert.doesNotMatch(html, /nothing else to do|On the server, grant this computer access|Open the server once/);
    // Otherwise the grant, for every case that leaves the device pending (an unbound `pair` code grants nothing).
    assert.match(html, /Control lets this computer follow and steer the server’s existing tasks and answer their approvals; starting new tasks there needs Full\./);
    assert.match(html, /To start new tasks there, or if the server still shows this computer as waiting for approval \(you chose no access, the command stopped waiting, or you used a code from <code>sudo panda-connect pair<\/code>, which grants nothing\), open its desktop menu <strong>PandaCode Connect › Change device access<\/strong>, pick this computer and choose <strong>Full<\/strong>, or run/);
    assert.ok(html.includes(`data-relay-grant-command>sudo panda-connect grant ${id} full</code>`));
  }
});

test('the waiting step follows `codeless`, not SSH: the confirmation, or a code with its command', () => {
  const codeless = waitingHtml('waiting', pairing({ codeless: true, confirmation: 'K7Q-4XM' }), 0, icon);
  assert.match(codeless, /<output class="pandaos-relay-confirm-code" data-relay-confirmation[^>]*>K7Q-4XM<\/output>/);
  assert.match(codeless, /Only this dialog shows it/);
  // The page grants nothing on the server's host: Control right away takes root's command, shown with a copy button.
  assert.doesNotMatch(codeless, /Approve and grant Control|approve-code/);
  const rid = pairing({ codeless: true }).requestId;
  assert.match(codeless, new RegExp(`run <code class="pandaos-relay-command">sudo panda-connect approve ${rid} --grant control</code> on the server as root instead of approving on the page`));
  assert.match(codeless, new RegExp(`data-relay-act="copy" data-relay-copy="sudo panda-connect approve ${rid} --grant control" aria-label="Copy the approve with Control command"`));
  assert.equal(approvalText(pairing({ codeless: true, confirmation: 'K7Q-4XM' })),
    'No code is needed: type the confirmation K7Q-4XM on the page, then approve only if the page shows this computer’s device name and key fingerprint.');
  // SSH, but the connect secret could not be read: the page needs a code, and the dialog says which command prints it.
  const needsCode = waitingHtml('waiting', pairing({ via: 'ssh', codeless: false, requestId: 'req1' }), 0, icon);
  assert.match(needsCode, /PandaCode couldn’t read the server’s connect secret over SSH, so this request needs a code\./);
  assert.match(needsCode, /<code class="pandaos-relay-command">sudo panda-connect approve req1<\/code>/);
  // Its exact command has a copy button with an accessible name; a codeless page has none.
  assert.match(needsCode, /<p class="pandaos-relay-copy-row"><button type="button" class="secondary-button pandaos-relay-copy" data-relay-act="copy" data-relay-copy="sudo panda-connect approve req1" aria-label="Copy the approve command"><span>Copy<\/span><\/button><\/p>/);
  assert.doesNotMatch(waitingHtml('waiting', pairing({ via: 'https', codeless: false, requestId: undefined }), 0, icon), /data-relay-act="copy"/, 'no request id, nothing exact to copy');
  // The relay's page prints `approve` too, never its alias: the dialog names no alias either.
  assert.doesNotMatch(needsCode, /approve-code|alias/);
  assert.doesNotMatch(needsCode, /data-relay-confirmation|No code is needed/);
  assert.equal(approvalText(pairing({ via: 'ssh', codeless: false, requestId: 'req1' })),
    'PandaCode couldn’t read the server’s connect secret over SSH, so this request needs a code. Enter the code from sudo panda-connect approve req1 on your server, then approve only if the page shows this computer’s device name and key fingerprint.');
  assert.equal(approvalText(pairing({ via: 'https', codeless: false, requestId: 'req1' })),
    'Enter the code from sudo panda-connect approve req1 on your server, then approve only if the page shows this computer’s device name and key fingerprint.');
  // A codeless reply from a relay without confirmations: just approve.
  assert.equal(approvalText(pairing({ codeless: true, confirmation: null })), 'No code is needed: approve only if the page shows this computer’s device name and key fingerprint.');
});

test('Remote access names the same server-side revoke as the dialog (it keeps its own copy so the dialog stays lazy)', async () => {
  const { REVOKE_MENU, revokeCommand } = await import('../src/pandaos-connect-relay-markup.ts');
  const settings = readFileSync(new URL('../src/remote-settings.ts', import.meta.url), 'utf8');
  assert.ok(settings.includes(`export const PANDAOS_REVOKE_MENU = '${REVOKE_MENU}';`));
  assert.equal(revokeCommand('abc'), 'sudo panda-connect revoke abc');
  assert.ok(settings.includes('run sudo panda-connect revoke ${id}'));
});

test('after the Grant panel gave Full, the done step no longer sends the user elsewhere to grant Full', () => {
  const panel = '<div class="pandaos-relay-next pandaos-setup-grant" data-setup-grant="done">PANEL</div>';
  const device = { ...onPandaOs, device: { id: '3f2a9c1e-0000-4000-8000-000000000001', name: 'Laptop', fingerprint: 'ab' }, serverHost: { ...SERVER, granted: false } };
  for (const start of [pairing({ codeless: true, confirmation: 'K7Q-4XM' }), pairing({ codeless: false })]) {
    const full = doneHtml(device, start, icon, true, panel, 'full');
    assert.match(full, /<h4>Next: start a task on pandaos-box<\/h4>/);
    assert.equal(full.split('PANEL').length, 2, 'the panel shows once');
    assert.match(full, /<p data-relay-run-on>To start a task there, choose <strong>pandaos-box<\/strong> under <strong>Run on<\/strong>/);
    assert.doesNotMatch(full, /data-relay-full|give this computer <strong>Full<\/strong>|grant [0-9a-f-]+ full|Once it has Full/);
    // After Control the Full route stays: Full still has to be given on the server.
    assert.match(doneHtml(device, start, icon, true, panel, 'control'), /data-relay-full/);
  }
  // Without the panel (HTTPS, or a root grant), `full` from nowhere changes nothing.
  assert.match(doneHtml(device, pairing({ codeless: true }), icon, true, '', 'full'), /Next: open the server/);
});

test('"Too many wrong codes" follows whether the request needed a code, not the transport', () => {
  const text = auth('PAIR_FAILED');
  // An SSH request started without the connect secret needs a code: the hint names where codes come from.
  assert.match(classifyFailure(text, 'ssh', true).hint, /sudo panda-connect approve <request id>/);
  assert.match(classifyFailure(text, 'url', true).hint, /type the code it prints on the approval page/);
  // A codeless request: the confirmation this dialog shows, never a code.
  const codeless = classifyFailure(text, 'ssh', false).hint;
  assert.match(codeless, /type the confirmation this dialog shows/);
  assert.doesNotMatch(codeless, /panda-connect approve|wrong codes/);
  // The default when nothing is known: HTTPS needs a code, SSH is codeless.
  assert.equal(classifyFailure(text, 'url').hint, classifyFailure(text, 'url', true).hint);
  assert.equal(classifyFailure(text, 'ssh').hint, codeless);
  // docs/pandaos.md says the same: only a request that needs a code ends this way.
  const docs = readFileSync(new URL('../docs/pandaos.md', import.meta.url), 'utf8');
  assert.match(docs, /\| \*\*Too many wrong codes\*\* \| Nothing was approved\. This ends only a request that needs a code \(any HTTPS request, or an SSH one started without the connect secret\), so \*\*Try again\*\* for a new request, then on the server run `sudo panda-connect approve <request id>`/);
});

test('"Too many authentication failures" is an SSH sign-in failure, like "Permission denied"', () => {
  const failure = classifyFailure('SSH could not open the tunnel: Received disconnect from 10.0.0.2 port 22:2: Too many authentication failures. Check that ssh signs in to the server with your key, without a password prompt.', 'ssh');
  assert.equal(failure.kind, 'login');
  assert.match(failure.hint, /Set up this server/);
});
