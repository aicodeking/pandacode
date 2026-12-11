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

/* Set up this server (src/pandaos-server-setup.ts, src/pandaos-server-setup-markup.ts, src-tauri/src/remote/server_setup.rs):
 * every error kind the native side reports maps to wording the user can act on; the password fields are labelled,
 * never prefilled and never autofilled; and the password is read once, sent only to the setup commands, and forgotten
 * when refused or when the dialog closes. */
const markup = await import('../src/pandaos-server-setup-markup.ts');
const { createServerSetup, SETUP_PASSWORD, GRANT_PASSWORD } = await import('../src/pandaos-server-setup.ts');
const { SELF_RELAY_PANDACODE_TEXT, CUSTOM_BUILDS_DOCS, PANDAOS_DOCS_REF } = await import('../src/pandaos-connect-relay-markup.ts');
const { PREVIEW_SETUP_COMMANDS } = await import('../src/preview-relay-setup.ts');
const { classifySetupFailure, setupHtml, grantPanelHtml, freshSteps, manualKeyCommand, NEWER_PANDACODE_DOCS, SETUP_DOCS, MANUAL_KEY_DOCS, NOT_SEEN_HINT } = markup;

const read = path => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
const icon = name => `<i data-icon="${name}"></i>`;
/** server_setup.rs's error kinds (`pub(crate) const NAME: &str = "kind";`). */
const nativeKinds = () => new Map([...read('src-tauri/src/remote/server_setup.rs').matchAll(/pub\(crate\) const ([A-Z_]+): &str = "([a-z_]+)";/g)].map(m => [m[1], m[2]]));
const view = (over = {}) => ({ steps: freshSteps(), running: false, ready: false, remembered: false, ...over });

test('every error kind the native side reports has its own wording, and the kind is never shown', () => {
  const kinds = nativeKinds();
  assert.ok(kinds.size >= 10, `found ${[...kinds.keys()].join(', ')}`);
  for (const [name, kind] of kinds) {
    const failure = classifySetupFailure(`${kind}: Something the server said.`);
    if (name === 'SETUP_FAILED') assert.equal(failure.kind, 'other');
    else assert.notEqual(failure.kind, 'other', `${name} (${kind}) is told apart`);
    assert.equal(failure.detail, 'Something the server said.');
    assert.ok(!`${failure.title} ${failure.hint}`.includes(kind), `${kind} never reaches the user`);
  }
  // The password failures put the password field first; the others don't.
  for (const kind of ['setup_password_needed', 'setup_password_wrong', 'sudo_password_wrong', 'sudo_password_needed']) assert.equal(classifySetupFailure(`${kind}: x`).password, true, kind);
  for (const kind of ['setup_password_refused', 'sudo_denied', 'own_relay_unsupported', 'own_relay_missing']) assert.ok(!classifySetupFailure(`${kind}: x`).password, kind);
});

test('a server without own-relay support gets the existing “needs a newer PandaCode” guidance', () => {
  const unsupported = classifySetupFailure('own_relay_unsupported: lacks own-relay support');
  assert.equal(unsupported.title, 'The server’s PandaCode needs a newer build');
  assert.ok(unsupported.hint.includes(SELF_RELAY_PANDACODE_TEXT.replace(/<[^>]+>/g, '')), unsupported.hint);
  assert.ok(unsupported.hint.includes('Nothing was changed.'));
  assert.equal(unsupported.learnMore.href, NEWER_PANDACODE_DOCS);
  assert.equal(classifySetupFailure('own_relay_missing: x').learnMore.href, CUSTOM_BUILDS_DOCS);
  // Every docs link resolves to a heading or anchor that exists.
  const slug = heading => heading.toLowerCase().replace(/[^a-z0-9 -]/g, '').trim().replace(/ /g, '-');
  const anchors = path => new Set([...read(path).matchAll(/^#+ (.+)$/gm)].map(m => slug(m[1])).concat([...read(path).matchAll(/<a id="([^"]+)">/g)].map(m => m[1])));
  for (const href of [NEWER_PANDACODE_DOCS, SETUP_DOCS, MANUAL_KEY_DOCS]) {
    const [file, anchor] = href.split(`/blob/${PANDAOS_DOCS_REF}/`)[1].split('#');
    assert.ok(anchors(file).has(anchor), `${file}#${anchor} exists`);
  }
});

test('the setup step: labelled password field, never prefilled or autofilled, steps with their state for screen readers', () => {
  const html = setupHtml('panda@box:22', 'panda', view(), icon);
  assert.match(html, /<label for="pandaos-relay-setup-password">Password for panda on the server<\/label>/);
  assert.match(html, /<input id="pandaos-relay-setup-password" type="password" autocomplete="off"[^>]*aria-describedby="pandaos-relay-setup-password-help"/);
  assert.doesNotMatch(html, /value=/, 'never prefilled');
  assert.match(html, /aria-labelledby="pandaos-relay-setup-title" aria-busy="false"/);
  assert.match(html, /<h3 id="pandaos-relay-setup-title" tabindex="-1">Set up this server<\/h3>/);
  assert.equal((html.match(/data-state="todo"/g) ?? []).length, 3);
  assert.match(html, /\(not started\)/);
  const running = setupHtml('panda@box:22', 'panda', view({ running: true, steps: { key: 'done', check: 'done', relay: 'running' }, progress: 'Step 3/3: nixos-rebuild switch' }), icon);
  assert.match(running, /aria-busy="true"/);
  assert.match(running, /data-setup-step="relay" data-state="running" aria-current="step"/);
  assert.match(running, /Step 3\/3: nixos-rebuild switch/);
  assert.match(running, /<input id="pandaos-relay-setup-password"[^>]* disabled>/);
  assert.match(running, /data-relay-act="setup-run" disabled aria-disabled="true">Setting up…/);
  const ready = setupHtml('panda@box:22', 'panda', view({ ready: true, relay: 'on', installed: { key: 'added' } }), icon);
  assert.doesNotMatch(ready, /type="password"/, 'no password field once done');
  assert.match(ready, /data-relay-act="setup-continue">Continue/);
  assert.match(ready, /The server now runs its own relay, and PandaCode’s key is on it/);
});

test('failures show as an alert; a keys-only server gets PandaCode’s key to add on its console', () => {
  const failure = classifySetupFailure('setup_password_refused: The server accepts only SSH keys.');
  const key = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFBhbmRhQ29kZS1rZXktZm9yLXRlc3RzLW9ubHkwMDAw pandacode-pandaos';
  const html = setupHtml('panda@box:22', 'panda', view({ failure, publicKey: key, steps: { key: 'failed', check: 'todo', relay: 'todo' } }), icon);
  assert.match(html, /role="alert" data-kind="password-refused"/);
  assert.match(html, /<h4 id="pandaos-relay-setup-error" tabindex="-1">This server accepts SSH keys only<\/h4>/);
  const escaped = manualKeyCommand(key).replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/>/g, '&gt;');
  assert.ok(html.includes(`<code class="pandaos-relay-command" data-setup-manual-key>${escaped}</code>`), 'the console command, with a copy button');
  assert.match(html, /aria-label="Copy the add-key command"/);
  assert.match(html, /Set up server again/);
  const wrong = setupHtml('panda@box:22', 'panda', view({ failure: classifySetupFailure('setup_password_wrong: no') }), icon);
  assert.match(wrong, /aria-invalid="true"/);
});

test('Grant asks for the password only when the dialog has none, and says what Control means once done', () => {
  const ask = grantPanelHtml({ state: 'idle', remembered: false, level: 'control' }, 'Home NAS', 'dev-1', icon);
  assert.match(ask, /<label for="pandaos-relay-grant-password">Your password on the server \(for sudo\)<\/label>/);
  assert.match(ask, /type="password" autocomplete="off"/);
  assert.match(ask, /sudo panda-connect grant dev-1 control/);
  assert.match(ask, /data-relay-act="grant-access">Grant Control</);
  assert.doesNotMatch(grantPanelHtml({ state: 'idle', remembered: true, level: 'control' }, 'Home NAS', 'dev-1', icon), /type="password"/);
  const done = grantPanelHtml({ state: 'done', remembered: true, level: 'control', granted: 'control' }, 'Home NAS', 'dev-1', icon);
  assert.match(done, /data-setup-granted tabindex="-1"/);
  assert.match(done, /Starting new tasks there needs Full/);
});

test('Grant offers Control or Full, each explained, and the command and button follow the choice', () => {
  const control = grantPanelHtml({ state: 'idle', remembered: true, level: 'control' }, 'Home NAS', 'dev-1', icon);
  assert.match(control, /<fieldset class="pandaos-setup-levels" data-setup-levels><legend>Access to give this computer<\/legend>/);
  assert.match(control, /<input type="radio" name="pandaos-relay-grant-level" id="pandaos-relay-grant-level-control" value="control" checked aria-describedby="pandaos-relay-grant-level-control-means"><label for="pandaos-relay-grant-level-control"><strong>Control<\/strong><\/label>/);
  assert.match(control, /id="pandaos-relay-grant-level-control-means">Follow and steer the server’s existing tasks and answer their approvals\. It can’t start new tasks there\.</);
  assert.match(control, /id="pandaos-relay-grant-level-full-means">Everything Control does, and start new tasks on the server: choose it under Run on when you start a task here\.</);
  assert.doesNotMatch(control, /value="full" checked/);
  const full = grantPanelHtml({ state: 'idle', remembered: true, level: 'full' }, 'Home NAS', 'dev-1', icon);
  assert.match(full, /value="full" checked/);
  assert.match(full, /<code class="pandaos-relay-command" data-setup-grant-command>sudo panda-connect grant dev-1 full<\/code>/);
  assert.match(full, /data-relay-act="grant-access">Grant Full</);
  assert.match(grantPanelHtml({ state: 'running', remembered: true, level: 'full' }, 'Home NAS', 'dev-1', icon), /Granting Full…/);
  assert.match(grantPanelHtml({ state: 'running', remembered: true, level: 'full' }, 'Home NAS', 'dev-1', icon), /value="full" checked disabled/);
  const done = grantPanelHtml({ state: 'done', remembered: true, level: 'full', granted: 'full' }, 'Home NAS', 'dev-1', icon);
  assert.match(done, /data-setup-granted-level="full"/);
  assert.match(done, /gave this computer Full: it can start new tasks there \(choose the server under Run on\)/);
  assert.doesNotMatch(done, /needs Full/);
});

test('the Grant level is chosen in the panel, sent to the native side, and the Done step learns what was granted', async () => {
  const h = harness({ remote_relay_setup_grant: args => ({ granted: args.level }) });
  h.fields[GRANT_PASSWORD].value = 'inert-pw';
  assert.equal(h.setup.granted(), undefined);
  h.setup.chooseLevel('full');
  assert.equal(h.redraws.at(-1), '#pandaos-relay-grant-level-full', 'focus stays on the chosen radio');
  assert.match(h.announced.at(-1), /^Full chosen\. Choose Grant Full to give it\.$/);
  h.setup.chooseLevel('admin');
  assert.match(h.setup.grantHtml('Home NAS', 'dev-1', icon), /Grant Full</, 'an unknown level changes nothing');
  await h.setup.grant('dev-1', 'dev-nas');
  assert.equal(h.calls.at(-1).args.level, 'full');
  assert.equal(h.setup.granted(), 'full');
  assert.match(h.announced.at(-1), /^Full granted\./);
  h.setup.reset();
  assert.equal(h.setup.granted(), undefined);
  assert.match(h.setup.grantHtml('Home NAS', 'dev-1', icon), /Grant Control</, 'a fresh panel starts at Control');
});

test('setup help says PandaOS’s SSH takes keys only by default and the password is for sudo', () => {
  const html = setupHtml('panda@box:22', 'panda', view(), icon);
  assert.match(html, /<small id="pandaos-relay-setup-password-help">For sudo, to turn on the relay\. PandaOS’s SSH accepts keys only by default, so it is not used to sign in there; on a server that also takes passwords over SSH, PandaCode signs in with it once to add its key\. Never saved\.<\/small>/);
});

test('warnings from own-relay on show at the setup step, with the ready message', async () => {
  const line = 'alice is not a connect user and was not added: to let alice pair devices over SSH, add "alice" to services.panda-relay.connectUsers in your configuration, then: sudo nixos-rebuild switch --flake /etc/pandaos#pandaos';
  const h = harness({
    remote_relay_setup_install: () => ({ key: 'present', signedInWith: 'key', publicKey: 'k', fingerprint: 'f' }),
    remote_relay_setup_relay: (_args, listener) => { listener({ line }); return { relay: 'already-on', warnings: [line, 7] }; },
  });
  await h.setup.run();
  const html = h.setup.html('alice@box:22', 'alice', icon);
  assert.match(html, /data-setup-ready/);
  assert.match(html, /<div class="pandaos-relay-error pandaos-setup-warning" role="note" data-setup-warnings>/);
  assert.ok(html.includes('alice is not a connect user and was not added'), 'shown at this step');
  assert.match(html, /Until that is done, connecting as this SSH user is refused by the server’s relay/);
  assert.ok(html.indexOf('data-setup-ready') < html.indexOf('data-setup-warnings'));
  assert.ok(h.announced.some(text => text.includes('Note from the server: alice is not a connect user')));
  assert.ok(!h.announced.includes(line), 'a warning is not announced as a progress step');
});

test('the not-seen advice is word for word the same in the dialog and docs/pandaos.md', () => {
  assert.equal(classifySetupFailure('grant_not_seen: x', 'grant').hint, NOT_SEEN_HINT);
  const docs = read('docs/pandaos.md');
  assert.ok(docs.includes(NOT_SEEN_HINT.replace(/’/g, "'")), 'docs/pandaos.md quotes the dialog’s advice');
});

/** A dialog body with the two password fields, and a host that records calls and answers from `replies`. */
function harness(replies) {
  const fields = { [SETUP_PASSWORD]: { value: '' }, [GRANT_PASSWORD]: { value: '' } };
  const calls = [], announced = [], redraws = [], keyStops = [];
  let listener;
  const host = {
    async call(command, args) { calls.push({ command, args: structuredClone(args ?? {}) }); return replies[command](args ?? {}, listener); },
    async listen(name, callback) { assert.equal(name, 'remote://relay-setup'); listener = callback; return () => { listener = undefined; }; },
  };
  const setup = createServerSetup({
    host, body: { querySelector: selector => fields[selector] ?? null }, endpoint: () => ({ kind: 'ssh', host: 'box', user: 'panda', port: 22 }),
    redraw: focus => redraws.push(focus), announce: text => announced.push(text), hostKey: state => { keyStops.push(state); return true; },
  });
  return { setup, fields, calls, announced, redraws, keyStops };
}

test('the password is read once, cleared from its field, sent only to the setup commands, and forgotten on close', async () => {
  const h = harness({
    remote_relay_setup_install: () => ({ key: 'added', signedInWith: 'password', publicKey: 'k', fingerprint: 'f' }),
    remote_relay_setup_relay: (_args, listener) => { listener({ line: 'Step 0/3: ok' }); listener({ line: 'Step 3/3: nixos-rebuild switch' }); return { relay: 'on' }; },
    remote_relay_setup_grant: args => ({ granted: args.level }),
  });
  h.fields[SETUP_PASSWORD].value = 'inert-pw';
  await h.setup.run();
  assert.equal(h.fields[SETUP_PASSWORD].value, '', 'the field is emptied once read');
  assert.deepEqual(h.calls.map(c => c.command), ['remote_relay_setup_install', 'remote_relay_setup_relay']);
  assert.equal(h.calls[0].args.password, 'inert-pw');
  assert.equal(h.calls[1].args.sudoPassword, 'inert-pw');
  assert.ok(h.announced.some(text => text.startsWith('Turning on the server’s own relay')), 'progress is announced');
  assert.ok(h.announced.includes('Step 3/3: nixos-rebuild switch'));
  assert.equal(h.redraws.at(-1), '[data-relay-act="setup-continue"]', 'focus moves to Continue');
  assert.match(h.setup.html('panda@box:22', 'panda', icon), /The server now runs its own relay/);
  for (const text of h.announced) assert.ok(!text.includes('inert-pw'));
  // Grant Control reuses the password typed once, with no field.
  assert.doesNotMatch(h.setup.grantHtml('Home NAS', 'dev-1', icon), /type="password"/);
  await h.setup.grant('dev-1', 'dev-nas');
  assert.deepEqual(h.calls.at(-1), { command: 'remote_relay_setup_grant', args: { endpoint: { kind: 'ssh', host: 'box', user: 'panda', port: 22 }, deviceId: 'dev-1', hostId: 'dev-nas', level: 'control', sudoPassword: 'inert-pw' } });
  assert.equal(h.redraws.at(-1), '[data-setup-granted]');
  h.setup.forget();
  assert.match(h.setup.grantHtml('Home NAS', 'dev-1', icon), /type="password"/, 'forgotten: the field asks again');
});

test('a refused password is forgotten and its field takes focus; a host-key stop goes to the dialog’s host-key check', async () => {
  let installs = 0;
  const h = harness({
    remote_relay_setup_install: () => { installs++; throw new Error(installs === 1 ? 'setup_password_wrong: The server did not accept that password.' : 'host_key_unknown: This computer has not seen the server’s SSH host key yet, so SSH stopped before signing in.'); },
  });
  h.fields[SETUP_PASSWORD].value = 'inert-wrong';
  await h.setup.run();
  assert.equal(h.redraws.at(-1), SETUP_PASSWORD);
  const html = h.setup.html('panda@box:22', 'panda', icon);
  assert.match(html, /The server didn’t accept that password/);
  assert.match(html, /data-setup-step="key" data-state="failed"/);
  assert.doesNotMatch(html, /Leave empty to use the password/, 'not remembered any more');
  await h.setup.run();
  assert.equal(h.calls.at(-1).args.password, null, 'nothing remembered: no password is sent');
  assert.equal(h.keyStops.length, 1);
  assert.equal(h.keyStops[0].step, 'scanning');
});

test('Grant against a host that has never seen this computer: it names the host to reach first, and a not-seen failure points at the command above', async () => {
  // As the native side answers when the server's host still has no record of this computer (grants/admin.rs).
  const h = harness({ remote_relay_setup_grant: () => { throw new Error('grant_not_seen: The server\'s PandaCode host has not seen this computer yet.'); } });
  h.fields[GRANT_PASSWORD].value = 'inert-pw';
  await h.setup.grant('dev-1', 'dev-nas');
  assert.equal(h.calls.at(-1).args.hostId, 'dev-nas', 'the server host is named, so the native side reaches it over the relay before granting');
  assert.equal(h.redraws.at(-1), '#pandaos-relay-grant-error');
  const html = h.setup.grantHtml('Home NAS', 'dev-1', icon);
  assert.match(html, /role="alert" data-kind="not-seen"/);
  assert.match(html, /The server hasn’t seen this computer yet/);
  // The command is shown above the error in the panel: the hint says "above", and names no UI that does not exist.
  assert.ok(html.indexOf('sudo panda-connect grant dev-1 control') < html.indexOf('role="alert"'), 'the command comes first');
  assert.match(html, /run the grant command on the server/);
  assert.doesNotMatch(html, /command below|Settings → Remote access/);
  assert.match(html, /data-relay-act="grant-access">Grant Control</, 'Grant can be chosen again');
  // No host named (an older relay): null, never a made-up id.
  await h.setup.grant('dev-1');
  assert.equal(h.calls.at(-1).args.hostId, null);
});

test('a Grant failure the panel does not know is about granting, not about setting up', () => {
  const failure = classifySetupFailure('setup_failed: Granting Control on the server failed.', 'grant');
  assert.equal(failure.title, 'Granting access didn’t finish');
  assert.doesNotMatch(failure.hint, /host, user and port/);
  assert.equal(classifySetupFailure('setup_failed: x').title, 'Setting up the server didn’t finish');
});

test('the preview mocks exactly the commands server_setup.rs registers', () => {
  const lib = read('src-tauri/src/lib.rs');
  const registered = [...lib.matchAll(/remote::server_setup::(remote_relay_setup_[a-z_]+)/g)].map(m => m[1]).sort();
  assert.deepEqual([...PREVIEW_SETUP_COMMANDS].sort(), registered);
  const relayPreview = read('src/preview-relay.ts');
  for (const name of PREVIEW_SETUP_COMMANDS) assert.ok(relayPreview.includes(`'${name}'`), `preview-relay.ts lists ${name}`);
  assert.ok(read('docs/ipc.md').includes('remote_relay_setup_install'), 'docs/ipc.md documents the commands');
});
