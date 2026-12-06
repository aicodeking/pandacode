import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { register } from 'node:module';
// src/preview-pandaos.ts (the browser preview's pandaos.rs stand-in) imports './pandaos-model' without an extension,
// as Vite resolves it: let Node resolve extensionless relative imports to their .ts file too.
register('data:text/javascript,' + encodeURIComponent(`export async function resolve(spec, ctx, next) {
  if (spec.endsWith('.svg?raw')) return next("data:text/javascript,export default %27%27", ctx);
  if (/^\\.\\.?\\//.test(spec) && !/\\.[cm]?[jt]s$/.test(spec)) { try { return await next(spec + '.ts', ctx); } catch {} }
  return next(spec, ctx);
}`));
const {
  ACCESS_REQUIRED_ERROR, BOAT_CONNECT_HTTPS_ERROR, BOAT_URL_QUERY_ERROR, BOAT_URL_SHELL_ERROR, DOMAIN_ERROR,
  PORT_ERROR, PROFILES, SSH_HOST_ERROR, SSH_META_ERROR, T3_ACCESS_NOTE, T3_EXCLUSIVE_ERROR,
  accessOnly, accessSummary, buildChecklist, boatApiBase, boatEndpointLabel, boatConnectError, boatMatchesTarget, boatMatchesUrl, boatOrigin, boatUrlError,
    buildInstallAgentPrompt,
  chosenHarness, connectUrl, defaultBoatUrl, defaultTarget, discardQuestion, fieldError, fromWire, fromWireSnapshot, harnessesOf, hasEdits,
  invalidMessageFor, labelError, launchConfirmQuestion, launchState, launchSummaryRows, linuxDevices, liveContext, matchedDevice,
  normalizeTarget, parsePortInput, plural, riskyAutoSend, sameName, signInActive, signInPlace, targetSubtitle, targetTitle, toWire, unlocked, unsaved,
} = await import('../src/pandaos-model.ts');
const { validateTarget } = await import('../src/pandaos-core.ts');
const { boatFormMarkup, boatFormView } = await import('../src/pandaos-wizard-markup.ts');
async function previewHooks() {
  globalThis.window ??= {};
  const preview = await import('../src/preview-pandaos.ts');
  preview.installPandaOsHooks();
  return preview;
}
/** The shared fixture's exact size: every entry is checked by the wizard AND the preview store, none skipped. */
const FIXTURE_TOTAL = 149;
const MODES = ['connect', 'install-remote', 'install-usb', 'boat-server'];
const target = (mode, over = {}) => ({ ...defaultTarget(mode), ...over });
const remote = (over = {}) => target('install-remote', { sshHost: '203.0.113.10', domain: 'boat.example.com', acmeEmail: 'ops@example.com',
  ...over });
const boat = (over = {}) => target('boat-server', { boatApiUrl: 'https://api.boat.example.com/api/v1', ...over });
const errors = value => validateTarget(value).errors;
/** TargetInput's fields in src-tauri/src/pandaos.rs, as serde's camelCase names them. */
function rustInputFields() {
  const source = readFileSync(new URL('../src-tauri/src/pandaos.rs', import.meta.url), 'utf8');
  const body = source.match(/pub struct TargetInput \{([\s\S]*?)\n\}/)[1];
  return [...body.matchAll(/pub (\w+):/g)].map(([, name]) => name.replace(/_([a-z0-9])/g, (_, c) => c.toUpperCase()));
}
test('defaults: every mode starts with the profile, access and CLIs it needs', () => {
  const shape = mode => { const t = defaultTarget(mode); return [t.mode, t.profile, t.pandaConnect, t.agentClis]; };
  assert.deepEqual(shape('connect'), ['connect', 'headless', true, ['claude-code']]);
  assert.deepEqual(shape('install-remote'), ['install-remote', 'server', true, ['claude-code']]);
  assert.deepEqual(shape('install-usb'), ['install-usb', 'headless', true, ['claude-code']]);
  assert.deepEqual(shape('boat-server'), ['boat-server', 'server', false, []]);
  assert.equal(defaultTarget().mode, 'connect');
  for (const mode of MODES) {
    const t = defaultTarget(mode);
    assert.equal(t.deviceName, 'pandaos');
    // Installed PandaOS uses panda over SSH; the remote installer defaults to root.
    assert.equal(t.sshUser, mode === 'install-remote' ? 'root' : 'panda', mode);
    assert.deepEqual([t.sshPort, t.installMethod, t.trustMode, t.checkedSteps, t.t3Connect, t.t3Direct], [22, 'kexec', 'trusted', [], false,
      false], mode);
  }
  // Fresh objects: editing one default never leaks into the next.
  defaultTarget('connect').agentClis.push('codex');
  assert.deepEqual(defaultTarget('connect').agentClis, ['claude-code']);
});
test('normalizeTarget keeps a valid record for each mode as it is', () => {
  for (const mode of MODES) {
    const full = { ...defaultTarget(mode), id: `id-${mode}`, label: 'Lab', deviceName: 'workbench', sshHost: 'box.example.com',
      sshPort: 2222, checkedSteps: ['dns'] };
    assert.deepEqual(normalizeTarget(full), full);
  }
});
test('normalizeTarget repairs partial and malformed records', () => {
  assert.deepEqual(normalizeTarget({}), defaultTarget('connect'));
  assert.deepEqual(normalizeTarget(null), defaultTarget('connect'));
  for (const mode of MODES) assert.deepEqual(normalizeTarget({ mode }), defaultTarget(mode));
  const fixed = normalizeTarget({
    mode: 'install-remote', profile: 'mainframe', sshPort: 0, installMethod: 'pxe', agentClis: ['codex', 'rm -rf', 7, 'opencode'],
    trustMode: 'everyone', checkedSteps: ['dns', 3, null], pandaConnect: 'yes', deviceName: 5, id: '',
  });
  const { profile, sshPort, installMethod, agentClis, trustMode, checkedSteps, pandaConnect, deviceName } = fixed;
  assert.deepEqual({ profile, sshPort, installMethod, agentClis, trustMode, checkedSteps, pandaConnect, deviceName },
    { profile: 'server', sshPort: 22, installMethod: 'kexec', agentClis: ['codex', 'opencode'], trustMode: 'trusted', checkedSteps: ['dns'],
      pandaConnect: true, deviceName: 'pandaos' });
  assert.equal('id' in fixed, false);
  assert.equal(normalizeTarget({ mode: 'warp' }).mode, 'connect');
  assert.equal(normalizeTarget({ sshPort: 2.5 }).sshPort, 22);
  assert.equal(normalizeTarget({ sshPort: '2222' }).sshPort, 2222);
  assert.equal(normalizeTarget({ installMethod: 'iso', trustMode: 'multi-tenant' }).installMethod, 'iso');
  assert.equal(normalizeTarget({ trustMode: 'multi-tenant' }).trustMode, 'multi-tenant');
});
test('validateTarget accepts a complete setup for every mode', () => {
  // A boat server never asks for a device name, SSH or access.
  for (const setup of [target('connect'), remote(), remote({ installMethod: 'iso', profile: 'headless', domain: '', acmeEmail: '' }),
    target('install-usb'),
    target('install-usb', { profile: 'server', domain: 'boat.example.com', acmeEmail: 'ops@example.com' }), boat(), boat({ deviceName: '',
      pandaConnect: false })]) {
    assert.deepEqual(validateTarget(setup), { valid: true, errors: {} }, JSON.stringify(setup));
  }
});
test('validateTarget: device names are required, short and plain', () => {
  for (const deviceName of ['', '   ']) assert.equal(errors(target('connect', { deviceName })).deviceName, 'Enter a device name.',
    JSON.stringify(deviceName));
  assert.equal(errors(target('connect', { deviceName: 'a'.repeat(61) })).deviceName, 'Keep the device name to 60 characters or fewer.');
  assert.equal(errors(target('connect', { deviceName: 'a'.repeat(60) })).deviceName, undefined);
  assert.equal(errors(target('connect', { deviceName: '-rf' })).deviceName, 'The device name can’t start with “-”.');
  for (const bad of ['box;reboot', 'my box', 'box$(id)', 'box`id`', "box'1", 'box|cat', 'box>out']) {
    assert.equal(errors(target('connect', { deviceName: bad })).deviceName,
      'The device name can’t contain spaces, quotes or shell symbols.', bad);
  }
  assert.equal(errors(target('connect', { deviceName: 'my_box' })).deviceName,
    'Use letters, numbers and dashes, starting with a letter or number.');
  assert.equal(errors(target('connect', { deviceName: 'work-bench-2' })).deviceName, undefined);
});
test('validateTarget: SSH host, user and port', () => {
  assert.equal(errors(remote({ sshHost: '' })).sshHost, 'Enter a host name or IP.');
  assert.equal(errors(remote({ sshHost: '-oProxyCommand=x' })).sshHost, 'The host can’t start with “-”.');
  assert.equal(SSH_META_ERROR, 'No spaces, quotes or shell symbols.');
  assert.ok(SSH_META_ERROR.length <= 36);
  assert.equal(errors(remote({ sshHost: 'box.example.com;id' })).sshHost, SSH_META_ERROR);
  assert.equal(errors(remote({ sshUser: 'ro ot' })).sshUser, SSH_META_ERROR);
  for (const bad of ['', '-x', 'a;b', 'a\tb', 'bad_host.example']) for (const field of ['sshHost', 'sshUser']) {
    const message = errors(remote({ [field]: bad }))[field];
    if (message) assert.ok([...message].length <= 36, `${field}=${JSON.stringify(bad)}: ${message}`);
  }
  assert.equal(errors(remote({ sshHost: 'bad_host.example' })).sshHost, SSH_HOST_ERROR);
  assert.equal(SSH_HOST_ERROR, 'Use a host name or an IP address.');
  for (const host of ['203.0.113.10', 'box.example.com', 'localhost', '2001:db8::1', '[2001:db8::1]', '::1']) {
    assert.equal(errors(remote({ sshHost: host })).sshHost, undefined, host);
  }
  assert.deepEqual(['', '-root', 'root;id', '9lives', 'panda'].map(sshUser => errors(remote({ sshUser })).sshUser),
    ['Enter an SSH user.', 'The SSH user can’t start with “-”.', SSH_META_ERROR, 'Use a Unix user like root.', undefined]);
  for (const port of [0, 65536, -1, 22.5, Number.NaN]) assert.equal(errors(remote({ sshPort: port })).sshPort, 'Use 1–65535.',
    String(port));
  for (const port of [1, 22, 2222, 65535]) assert.equal(errors(remote({ sshPort: port })).sshPort, undefined, String(port));
  // SSH is only asked for when the setup uses it: a remote install, or direct T3 Code over a tunnel.
  assert.deepEqual([errors(target('connect', { sshHost: '' })).sshHost, errors(target('connect', { t3Direct: true, sshHost: '' })).sshHost,
    errors(target('install-usb', { sshPort: 0 })).sshPort, errors(boat({ t3Direct: true, sshHost: '' })).sshHost], [undefined,
      'Enter a host name or IP.', undefined, undefined]);
});
test('validateTarget: server domain and ACME email', () => {
  assert.equal(errors(remote({ domain: '' })).domain, 'Enter the server’s base domain.');
  assert.equal(errors(remote({ domain: '-boat.example.com' })).domain, 'The domain can’t start with “-”.');
  assert.equal(errors(remote({ domain: 'boat example.com' })).domain, 'The domain can’t contain spaces, quotes or shell symbols.');
  assert.equal(DOMAIN_ERROR, 'Use lowercase letters, digits, dots and dashes (for example boat.example.com).');
  for (const domain of ['localhost', 'boat.example.c', 'Boat.Example.com']) assert.equal(errors(remote({ domain })).domain, DOMAIN_ERROR,
    domain);
  // The ACME email is optional (R8): empty or spaces-only is valid and stored as ''; a non-empty one is still checked.
  for (const empty of ['', '   ']) assert.equal(errors(remote({ acmeEmail: empty })).acmeEmail, undefined, JSON.stringify(empty));
  assert.equal(validateTarget(remote({ acmeEmail: '' })).valid, true);
  assert.equal(toWire(remote({ acmeEmail: '  ' })).acmeEmail, '');
  assert.deepEqual(['ops@example.com\n', '-ops@example.com', 'ops@example.com;id'].map(acmeEmail => errors(remote({ acmeEmail }))
    .acmeEmail),
    ['The email can’t contain control characters.', 'The email can’t start with “-”.',
      'The email can’t contain spaces, quotes or shell symbols.']);
  for (const acmeEmail of ['not-an-email', 'ops@localhost', 'ops.example.com', 'ops@Example.com']) {
    assert.equal(errors(remote({ acmeEmail })).acmeEmail, 'Enter an email like ops@example.com (lowercase domain).', acmeEmail);
  }
  // Only server installs ask for them.
  assert.deepEqual([remote({ profile: 'headless', domain: '', acmeEmail: '' }), target('install-usb', { profile: 'server' }),
    target('connect', { profile: 'server' })]
    .map(setup => errors(setup).domain), [undefined, 'Enter the server’s base domain.', undefined]);
});

test('validateTarget: boat API URLs are https, http only on localhost, and never carry credentials', () => {
  const url = value => errors(boat({ boatApiUrl: value })).boatApiUrl;
  for (const ok of ['https://api.boat.example.com/api/v1', 'http://localhost:8080/api/v1', 'http://127.0.0.1:8080/api/v1',
    'http://[::1]:8080/api/v1']) assert.equal(url(ok), undefined, ok);
  assert.equal(url(''), 'Enter the boat API URL.');
  for (const bad of ['http://api.boat.example.com/api/v1', 'ftp://api.boat.example.com']) assert.equal(url(bad),
    'Use https:// (plain http only for localhost).', bad);
  for (const bad of ['https://admin:hunter2@api.boat.example.com/api/v1', 'https://token@api.boat.example.com/api/v1']) assert.equal(url(
    bad), 'Leave credentials out of the URL; paste the API key below.', bad);
  assert.equal(url('api.boat.example.com'), 'Enter a full URL like https://api.boat.example.com/api/v1.');
  for (const bad of ['-https://x', 'https://api.example.com/$(id)']) assert.equal(url(bad),
    'The URL can’t contain spaces, quotes or shell symbols.', bad);
  assert.equal(errors(target('connect', { boatApiUrl: 'nope' })).boatApiUrl, undefined);
});

test('validateTarget: labels stay short and boxes need at least one way in', () => {
  assert.equal(errors(boat({ label: 'x'.repeat(61) })).label, 'Keep the name to 60 characters or fewer.');
  const none = { pandaConnect: false, t3Connect: false, t3Direct: false };
  assert.equal(ACCESS_REQUIRED_ERROR, 'Pick a way to reach the box to continue.');
  for (const setup of [target('connect', none), target('install-usb', { ...none, profile: 'desktop' }), remote({ ...none,
    profile: 'headless' })]) assert.equal(errors(setup).access, ACCESS_REQUIRED_ERROR, setup.mode);
  assert.equal(errors(remote(none)).access, undefined);
  assert.equal(errors(boat(none)).access, undefined);
  for (const key of ['pandaConnect', 't3Connect']) assert.equal(errors(target('connect', { ...none, [key]: true })).access, undefined, key);
  assert.equal(errors(target('connect', { ...none, t3Direct: true, sshHost: 'box.example.com' })).access, undefined);
  assert.equal(validateTarget(target('connect', none)).valid, false);
});

test('validateTarget: labels refuse control characters, and T3 Code Connect and Direct T3 Code are exclusive', () => {
  for (const label of ['Home\nboat', 'tab\there', 'bell\u0007', 'c1\u0085']) {
    assert.equal(errors(boat({ label })).label, 'The name can’t contain control characters.', JSON.stringify(label));
    assert.equal(errors(target('connect', { label })).label, 'The name can’t contain control characters.', JSON.stringify(label));
  }
  assert.equal(errors(boat({ label: 'Home boat' })).label, undefined);
  assert.equal(T3_EXCLUSIVE_ERROR, 'Choose either T3 Code Connect or Direct T3 Code, not both.');
  const both = target('connect', { t3Connect: true, t3Direct: true, sshHost: 'box.example.com' });
  assert.equal(errors(both).access, T3_EXCLUSIVE_ERROR);
  assert.equal(validateTarget(both).valid, false);
  assert.deepEqual([remote({ t3Connect: true, t3Direct: true }), target('connect', { t3Connect: true, t3Direct: false }), target('connect',
    { t3Connect: false, t3Direct: true, sshHost: 'box.example.com' })]
    .map(setup => errors(setup).access), [T3_EXCLUSIVE_ERROR, undefined, undefined]);
  // A boat server never carries T3 choices, so they never block it.
  assert.equal(errors(boat({ t3Connect: true, t3Direct: true })).access, undefined);
  assert.deepEqual([errors(remote({ sshHost: '203.0.113.10\n' })).sshHost, errors(remote({ sshUser: 'root\n' })).sshUser],
    ['No control characters.', 'No control characters.']);
  assert.equal(errors(target('connect', { deviceName: 'box\n' })).deviceName, 'The device name can’t contain control characters.');
});

test('parsePortInput: digits only, 1 to 65535', () => {
  assert.equal(PORT_ERROR, 'Use 1–65535.');
  for (const [raw, port] of [['22', 22], ['2222', 2222], [' 2222 ', 2222], ['65535', 65535], ['1', 1]]) assert.deepEqual(parsePortInput(
    raw), { port }, raw);
  for (const bad of ['22a', 'a22', '', '  ', '0', '65536', '-22', '22.5', '2 2', '1e3', '0x16', '123456']) {
    assert.deepEqual(parsePortInput(bad), { port: 0, error: PORT_ERROR }, JSON.stringify(bad));
  }
});

test('boat URLs: query strings and fragments are refused; boatApiBase and boatOrigin strip them', () => {
  const url = value => errors(boat({ boatApiUrl: value })).boatApiUrl;
  assert.equal(BOAT_URL_QUERY_ERROR, 'Remove query parameters or fragments from the URL; paste the API key below.');
  for (const bad of ['https://api.boat.example.com/api/v1?key=sk', 'https://api.boat.example.com/api/v1#key',
    'https://api.boat.example.com/api/v1?', 'https://api.boat.example.com/#', 'http://localhost:8080/api/v1?token=1']) {
    assert.equal(url(bad), BOAT_URL_QUERY_ERROR, bad);
    assert.equal(boatConnectError(bad), BOAT_URL_QUERY_ERROR, bad);
  }
  assert.equal(url('https://api.boat.example.com/api/v1\n'), 'The URL can’t contain control characters.');
  assert.deepEqual(['https://api.boat.example.com/api/v1?key=sk#frag', ' https://api.boat.example.com/api/v1/ ',
    'https://api.boat.example.com', 'not a url'].map(boatApiBase),
    ['https://api.boat.example.com/api/v1', 'https://api.boat.example.com/api/v1', 'https://api.boat.example.com', '']);
  assert.equal(boatOrigin('https://api.boat.example.com/api/v1?x=1'), 'https://api.boat.example.com');
  assert.equal(boatOrigin('nope'), '');
  // The prompt never repeats a query or fragment typed into the URL.
  assert.match(buildInstallAgentPrompt(boat({ boatApiUrl: 'https://api.boat.example.com/api/v1?key=sk-1#x' })).prompt,
    /^- boat API URL: https:\/\/api\.boat\.example\.com\/api\/v1$/m);
});

test('boatConnectError: connecting needs https, even where /healthz allows localhost', () => {
  for (const ok of ['https://api.boat.example.com/api/v1', '  HTTPS://api.boat.example.com/api/v1 ']) assert.equal(boatConnectError(ok),
    undefined, ok);
  assert.equal(boatConnectError('http://localhost:8080/api/v1'), BOAT_CONNECT_HTTPS_ERROR);
  assert.match(BOAT_CONNECT_HTTPS_ERROR, /requires an https:\/\/ URL/);
  assert.equal(boatConnectError('http://api.boat.example.com'), 'Use https:// (plain http only for localhost).');
  assert.equal(boatConnectError('https://u:p@api.boat.example.com'), 'Leave credentials out of the URL; paste the API key below.');
  assert.equal(boatConnectError(''), 'Enter the boat API URL.');
});
const FIXTURE = JSON.parse(readFileSync(new URL('./fixtures/pandaos-validation.json', import.meta.url), 'utf8'));
/** Each fixture category as the wizard checks it: the field's error under validateTarget for a setup that asks for it. */
const crossFieldWire = value => ({ ...toWire(remote({ t3Connect: true })), ...value });
const WIZARD_CHECKS = {
  deviceName: value => errors(target('connect', { deviceName: value })).deviceName,
  // An empty boat label is fine: toWire sends the boat's address (or "boat server") as its name instead.
  boatLabel: value => errors(boat({ label: value })).label,
  host: value => errors(remote({ sshHost: value })).sshHost,
  sshUser: value => errors(remote({ sshUser: value })).sshUser,
  domain: value => errors(remote({ domain: value })).domain,
  acmeEmail: value => errors(remote({ acmeEmail: value })).acmeEmail,
  boatApiUrl: value => errors(boat({ boatApiUrl: value })).boatApiUrl,
  crossField: value => {
    const wire = crossFieldWire(value);
    // The editable form can have a blank user; fromWire supplies a default for older saved records.
    return Object.values(errors({ ...fromWire(wire), sshUser: wire.sshUser }))[0];
  },
};
test('validation fixture: boatUrlError agrees with validateTarget, and boatConnectError only adds the https rule', () => {
  for (const value of FIXTURE.boatApiUrl.accept) {
    assert.equal(boatUrlError(value), undefined, value);
    assert.equal(boatConnectError(value), /^https:\/\//.test(value) ? undefined : BOAT_CONNECT_HTTPS_ERROR, value);
  }
  for (const value of FIXTURE.boatApiUrl.reject) {
    assert.equal(boatUrlError(value), WIZARD_CHECKS.boatApiUrl(value), JSON.stringify(value));
    assert.equal(typeof boatConnectError(value), 'string', JSON.stringify(value));
  }
  // Shell metacharacters in the host or path never reach a command, whatever WHATWG URL makes of them.
  for (const value of ['https://boat.example.com&id/api/v1', 'https://a&reboot&b.example.com/api/v1', 'https://a(b).example.com/api/v1',
    'https://boat.example.com/api/v1;id', 'https://boat.example.com/$(id)']) {
    assert.equal(boatUrlError(value), BOAT_URL_SHELL_ERROR, value);
    assert.equal(boatConnectError(value), BOAT_URL_SHELL_ERROR, value);
  }
});
/** The wire record the preview store (and pandaos.rs) receives for one fixture value. Names go in as typed:
 * toWire would trim them to 60 characters first. */
const PREVIEW_WIRE = {
  deviceName: value => ({ ...toWire(target('connect')), name: value }),
  // The wizard sends an empty boat label as the boat's address, so only non-empty labels reach the store.
  boatLabel: value => value ? { ...toWire(boat()), name: value } : toWire(boat({ label: value })),
  host: value => ({ ...toWire(remote()), host: value }),
  sshUser: value => ({ ...toWire(remote()), sshUser: value }),
  domain: value => ({ ...toWire(remote()), domain: value }),
  acmeEmail: value => ({ ...toWire(remote()), acmeEmail: value }),
  boatApiUrl: value => ({ ...toWire(boat()), boatApiUrl: value }),
  crossField: crossFieldWire,
};
test(`validation fixture: all ${FIXTURE_TOTAL} entries match validateTarget and the preview store across all 8 categories`, async () => {
  const categories = Object.keys(FIXTURE).filter(key => key !== 'malformedWireCases').sort();
  assert.deepEqual(categories, ['acmeEmail', 'boatApiUrl', 'boatLabel', 'crossField', 'deviceName', 'domain', 'host', 'sshUser']);
  assert.deepEqual(Object.keys(WIZARD_CHECKS).sort(), categories);
  assert.deepEqual(Object.keys(PREVIEW_WIRE).sort(), categories);
  const { invokePandaOs } = await previewHooks();
  const save = async wire => {
    try { await invokePandaOs('pandaos_save_target', { target: wire }); return undefined; }
    catch (error) { return String(error?.message ?? error); }
  };
  let checked = 0;
  for (const category of categories) {
    globalThis.window.__pandaosSeedTargets([]);
    for (const [list, valid] of [['accept', true], ['reject', false]]) {
      assert.ok(FIXTURE[category][list].length > 0, category + '.' + list);
      for (const value of FIXTURE[category][list]) {
        const label = category + '.' + list + ': ' + JSON.stringify(value);
        const wire = PREVIEW_WIRE[category](value);
        const wizardError = WIZARD_CHECKS[category](value), previewError = await save(wire);
        assert.equal(wizardError === undefined, valid, 'wizard ' + label + ': ' + wizardError);
        assert.equal(previewError === undefined, valid, 'preview ' + label + ': ' + previewError);
        if (category === 'crossField') {
          if (wizardError === 'Enter a host name or IP.') assert.equal(previewError, 'Enter the SSH host for this setup.', label);
          else if (wizardError === 'Enter an SSH user.') assert.equal(previewError, 'Enter the SSH user for this setup.', label);
          else if (wizardError === 'Use a Unix user like root.') assert.match(previewError, /^Enter an SSH user of up to \d+ letters/, label);
          else assert.equal(previewError, wizardError, label);
        }
        checked++;
      }
    }
  }
  assert.equal(checked, FIXTURE_TOTAL);
  assert.ok(FIXTURE.boatLabel.accept.includes(''), 'an empty boat label is accepted');
  assert.equal(toWire(boat({ label: '' })).name, 'api.boat.example.com');
  // Markup and quote characters never get stored as a name, whatever the mode (same messages as pandaos.rs validate_name).
  for (const name of ['foo" onclick="alert(1)', '<img src=x>', "it's", '<script>alert(1)</script>']) {
    assert.match(await save({ ...toWire(target('connect')), name }), /^Use a device name of up to 60 letters, digits and dashes/, name);
    assert.match(await save({ ...toWire(boat()), name }), /without quotes, < or >/, name);
  }
  assert.match(await save({ ...toWire(boat()), apiKey: 'sk-secret' }), /unknown field `apiKey`/);
  globalThis.window.__pandaosSeedTargets([]);
});

test('malformed wire fixture: preview rejects every case on save and stored-target load', async () => {
  const { invokePandaOs } = await previewHooks();
  const seed = window.__pandaosSeedTargets, wire = toWire(target('connect'));
  const stored = { ...wire, id: 'fixture-target', createdAt: 1, updatedAt: 2 };
  const before = seed([stored]);
  try {
    assert.equal(FIXTURE.malformedWireCases.length, 6);
    for (const patch of FIXTURE.malformedWireCases) {
      const label = JSON.stringify(patch);
      await assert.rejects(invokePandaOs('pandaos_save_target', { target: { ...wire, ...patch } }), Error, label);
      assert.throws(() => seed([stored, { ...stored, id: 'invalid-target', ...patch }]), Error, label);
      assert.deepEqual(await invokePandaOs('pandaos_load', {}), before, label);
    }
  } finally { seed([]); }
});
test('toWire sends exactly the fields pandaos.rs accepts, in camelCase', () => {
  const fields = rustInputFields();
  assert.deepEqual(fields, ['id', 'name', 'mode', 'profile', 'host', 'sshUser', 'sshPort', 'installMethod', 'domain', 'acmeEmail',
    'untrustedTenants', 'connectPandaCode', 'connectT3Code', 't3Direct', 'ownRelay', 'agentClis', 'boatApiUrl', 'remoteDeviceId', 'checkedSteps']);
  for (const mode of MODES) {
    const wire = toWire({ ...defaultTarget(mode), id: 'abc' });
    assert.deepEqual(Object.keys(wire).sort(), [...fields].sort(), mode);
    // Without an id the key is left out (serde default None), never sent as undefined.
    assert.deepEqual(Object.keys(toWire(defaultTarget(mode))).sort(), fields.filter(f => f !== 'id').sort(), mode);
  }
});
test('toWire maps a remote server install and trims every value', () => {
  const wire = toWire(remote({ deviceName: ' workbench ', sshHost: ' 203.0.113.10 ', sshUser: ' panda ', sshPort: 2222,
    domain: ' boat.example.com ', acmeEmail: ' ops@example.com ', trustMode: 'multi-tenant', t3Connect: true, agentClis: ['codex'],
    checkedSteps: ['dns'], boatApiUrl: 'https://stale.example.com', remoteDeviceId: ' device:01@connect/~ ' }));
  assert.deepEqual(wire, {
    name: 'workbench', mode: 'install-remote', profile: 'server', host: '203.0.113.10', sshUser: 'panda', sshPort: 2222,
      installMethod: 'kexec',
    domain: 'boat.example.com', acmeEmail: 'ops@example.com', untrustedTenants: true, connectPandaCode: true, connectT3Code: true,
      t3Direct: false, ownRelay: false,
    agentClis: ['codex'], boatApiUrl: '', remoteDeviceId: 'device:01@connect/~', checkedSteps: ['dns'],
  });
});
test('toWire clears fields another mode typed, so they never block a save', () => {
  const leftovers = { sshHost: 'old.example.com', sshUser: 'old', sshPort: 2200, domain: 'old.example.com', acmeEmail: 'old@example.com',
    trustMode: 'multi-tenant', boatApiUrl: 'https://old.example.com' };
  const connect = toWire(target('connect', leftovers));
  assert.deepEqual([connect.host, connect.sshUser, connect.sshPort, connect.domain, connect.acmeEmail, connect.untrustedTenants,
    connect.boatApiUrl], ['', '', 22, '', '', false, '']);
  const direct = toWire(target('connect', { ...leftovers, t3Direct: true }));
  assert.deepEqual([direct.host, direct.sshUser, direct.sshPort, direct.t3Direct], ['old.example.com', 'old', 2200, true]);
  const headless = toWire(remote({ ...leftovers, profile: 'headless' }));
  assert.deepEqual([headless.host, headless.domain, headless.acmeEmail, headless.untrustedTenants, headless.boatApiUrl], ['old.example.com',
    '', '', false, '']);
  const server = toWire(boat({ ...leftovers, boatApiUrl: 'https://api.boat.example.com/api/v1', profile: 'desktop', pandaConnect: true,
    t3Connect: true, t3Direct: true, ownRelay: true, agentClis: ['codex'] }));
  assert.deepEqual(server, {
    name: 'api.boat.example.com', mode: 'boat-server', profile: 'server', host: '', sshUser: '', sshPort: 22, installMethod: 'kexec',
    domain: '', acmeEmail: '', untrustedTenants: false, connectPandaCode: false, connectT3Code: false, t3Direct: false, ownRelay: false, agentClis: [],
    boatApiUrl: 'https://api.boat.example.com/api/v1', remoteDeviceId: '', checkedSteps: [],
  });
  assert.equal(toWire(boat({ label: ' Home boat ' })).name, 'Home boat');
  assert.equal(toWire(boat({ boatApiUrl: 'not a url' })).name, 'boat server');
  assert.equal(toWire(target('connect', { deviceName: 'x'.repeat(80) })).name.length, 60);
});

test('toWire never carries a secret, and copies its arrays', () => {
  const draft = { ...boat({ label: 'Home' }), apiKey: 'sk-secret', key: 'sk-secret', password: 'hunter2', token: 'tok' };
  const wire = toWire(draft);
  const json = JSON.stringify(wire);
  for (const secret of ['sk-secret', 'hunter2', 'tok"', 'apiKey', '"key"', 'password', 'token']) assert.equal(json.includes(secret), false,
    secret);
  const source = target('connect', { checkedSteps: ['a'] });
  const copy = toWire(source);
  copy.agentClis.push('codex'); copy.checkedSteps.push('b');
  assert.deepEqual(source.agentClis, ['claude-code']);
  assert.deepEqual(source.checkedSteps, ['a']);
});

test('fromWire round-trips toWire for every mode', () => {
  const samples = [
    { ...target('connect', { deviceName: 'workbench', t3Connect: true, agentClis: ['codex', 'opencode'],
      remoteDeviceId: 'device:01@connect/~', checkedSteps: ['panda-connect'] }), id: 't1' },
    { ...target('connect', { deviceName: 'tunnel', pandaConnect: false, t3Direct: true, sshHost: '2001:db8::1', sshUser: 'panda',
      sshPort: 2201 }), id: 't2' },
    { ...remote({ deviceName: 'srv', trustMode: 'multi-tenant', installMethod: 'iso' }), id: 't3' },
    { ...target('install-usb', { profile: 'desktop', deviceName: 'mini' }), id: 't4' },
    { ...boat({ label: 'Home boat', checkedSteps: ['healthz'] }), id: 't5' },
  ];
  for (const input of samples) {
    const stored = { ...toWire(input), createdAt: 100, updatedAt: 200 };
    const back = fromWire(stored);
    assert.deepEqual([back.id, back.createdAt, back.updatedAt], [input.id, 100, 200]);
    assert.deepEqual(toWire(back), toWire(input), input.mode);
    assert.equal(back.mode, input.mode);
    assert.deepEqual([back.label, back.deviceName], input.mode === 'boat-server' ? ['Home boat', 'pandaos'] : ['', input.deviceName],
      input.mode);
  }
});

test('fromWire fills what the native side left empty, and fromWireSnapshot tolerates garbage', () => {
  const minimal = fromWire({ id: 'x', name: 'box', mode: 'install-remote', profile: 'server' });
  assert.deepEqual([minimal.sshUser, minimal.sshPort, minimal.trustMode, minimal.createdAt], ['root', 22, 'trusted', 0]);
  assert.equal(fromWire({ mode: 'connect', name: '' }).deviceName, 'pandaos');
  assert.equal(fromWire({ untrustedTenants: true }).trustMode, 'multi-tenant');
  assert.equal(fromWire({}).id, '');
  assert.deepEqual(fromWireSnapshot(null), { sshInstalled: false, targets: [] });
  assert.deepEqual(fromWireSnapshot({ targets: 'nope', sshInstalled: 1 }), { sshInstalled: true, targets: [] });
  const snapshot = fromWireSnapshot({ sshInstalled: true, targets: [{ ...toWire(boat({ label: 'B' })), id: 'b', createdAt: 1,
    updatedAt: 2 }, { ...toWire(target('connect')), id: 'c', createdAt: 3, updatedAt: 4 }] });
  assert.deepEqual(snapshot.targets.map(t => [t.id, t.mode]), [['b', 'boat-server'], ['c', 'connect']]);
  assert.equal(snapshot.sshInstalled, true);
});

test('preview store: hostile or markup target ids are refused on save, seed and delete', async () => {
  const { invokePandaOs } = await previewHooks();
  globalThis.window.__pandaosSeedTargets([]);
  const attempt = async (command, args) => { try { await invokePandaOs(command, args); return undefined; } catch (error) { return String(
    error?.message ?? error); } };
  for (const id of ['"><img/src=x>', '<script>alert(1)</script>', "x' onmouseover='1", '-leading-dash', '_under', 'a b', 'a/b', 'x'.repeat(
    65)]) {
    assert.equal(await attempt('pandaos_save_target', { target: { ...toWire(target('connect')), id } }),
      'This PandaOS target id is not valid.', JSON.stringify(id));
    assert.throws(() => globalThis.window.__pandaosSeedTargets([{ ...toWire(target('connect')), id }]),
      /This PandaOS target id is not valid\./, JSON.stringify(id));
    assert.equal(await attempt('pandaos_delete_target', { id }), 'This PandaOS target no longer exists.', JSON.stringify(id));
  }
  const snapshot = await invokePandaOs('pandaos_load', {});
  assert.deepEqual(snapshot.targets, []);
  const seeded = globalThis.window.__pandaosSeedTargets([{ ...toWire(target('connect')), id: 'box-1' }]);
  assert.deepEqual(seeded.targets.map(t => t.id), ['box-1']);
  globalThis.window.__pandaosSeedTargets([]);
});

test('no test in this file is skipped or parked as todo', () => {
  const self = readFileSync(new URL(import.meta.url), 'utf8');
  for (const marker of ['test' + '.todo(', 'test' + '.skip(', '{ ' + 'skip:', '{ ' + 'todo:', 'it' + '.skip(']) assert.equal(self.includes(
    marker), false, marker);
});

test('preview enum parity: mode, profile, method and CLI ids refuse an edge NBSP or control character, as pandaos.rs does', async () => {
  globalThis.window ??= {};
  const { invokePandaOs } = await import('../src/preview-pandaos.ts');
  const save = async wire => { try { await invokePandaOs('pandaos_save_target', { target: wire }); return 'ok'; } catch (error) {
    return String(error?.message ?? error); } };
  const base = toWire(target('connect')), bad = { mode: /^Choose a valid mode: /, profile: /^Choose a valid profile: /,
    installMethod: /^Choose a valid install method: / };
  for (const [field, value] of [['mode', 'connect\u00A0'], ['mode', 'connect\r'], ['mode', '\u3000connect'], ['profile', 'headless\u00A0'],
    ['installMethod', 'iso\t']]) {
    assert.match(await save({ ...base, [field]: value }), bad[field], JSON.stringify(value));
  }
  for (const cli of ['claude-code\r', 'claude-code\u00A0', 'claude-code\n']) assert.match(await save({ ...base, agentClis: [cli] }),
    /is not a supported agent CLI/, JSON.stringify(cli));
  // ASCII-space padding is trimmed, exactly like Rust's trim_matches(' ').
  assert.equal(await save({ ...base, mode: ' connect ', agentClis: [' claude-code '] }), 'ok');
  globalThis.window.__pandaosSeedTargets?.([]);
});

test('preview store: raw list caps apply before dedup, and the cross-field rules match pandaos_validate.rs cross_check', async () => {
  const { invokePandaOs } = await previewHooks();
  const save = async wire => {
    globalThis.window.__pandaosSeedTargets([]);
    try { return (await invokePandaOs('pandaos_save_target', { target: wire })).saved; } catch (error) { return String(
      error?.message ?? error); }
  };
  const connect = toWire(target('connect')), times = (n, item) => Array.from({ length: n }, () => item);
  assert.deepEqual((await save({ ...connect, checkedSteps: times(32, 'dns'), agentClis: times(16, 'codex') })).checkedSteps, ['dns']);
  assert.deepEqual((await save({ ...connect, agentClis: times(16, 'codex') })).agentClis, ['codex']);
  assert.equal(await save({ ...connect, checkedSteps: times(33, 'dns') }), 'Track up to 32 checklist steps.');
  assert.equal(await save({ ...connect, agentClis: times(17, 'codex') }), 'Choose up to 16 agent CLIs.');
  assert.equal(await save({ ...connect, checkedSteps: times(10000, 'dns') }), 'Track up to 32 checklist steps.');
  const PREVIEW_HOST_ERROR = 'Enter a host name, IPv4 or IPv6 address (letters, digits, dots and dashes; IPv6 may use [brackets]).';
  const HOST = 'Enter the SSH host for this setup.', USER = 'Enter the SSH user for this setup.',
    DOMAIN = 'Enter the domain for this server install.';
  const usb = toWire(target('install-usb')), remoteWire = toWire(remote()), boatWire = toWire(boat()), none = { connectPandaCode: false,
    connectT3Code: false, t3Direct: false };
  const cases = [
    [{ ...remoteWire, host: '' }, HOST], [{ ...remoteWire, sshUser: '' }, USER],
    [{ ...connect, t3Direct: true, host: '' }, HOST],
    // A USB box does not exist yet: Direct T3 may leave its host empty, but a host that is typed must be valid and needs a user.
    [{ ...usb, t3Direct: true, host: '' }, null], [{ ...usb, t3Direct: true, host: 'bad host' }, PREVIEW_HOST_ERROR],
    [{ ...usb, t3Direct: true, host: 'box.example.com', sshUser: '' }, USER],
    [{ ...connect, t3Direct: true, host: 'box.example.com', sshUser: '' }, USER], [{ ...connect, host: '', sshUser: '' }, null],
    [{ ...boatWire, ...none, t3Direct: true, host: '', sshUser: '' }, null],
    // boatApiUrl: required on boat-server only.
    [{ ...boatWire, boatApiUrl: '' }, 'Enter the boat API address, such as https://boat.example.com.'], [{ ...connect, boatApiUrl: '' },
      null],
    // domain: server installs only (remote or USB), never connect + server.
    [{ ...remoteWire, domain: '' }, DOMAIN], [{ ...usb, profile: 'server', domain: '' }, DOMAIN],
    [{ ...connect, profile: 'server', domain: '' }, null], [{ ...usb, profile: 'desktop', domain: '' }, null],
    [{ ...usb, ...none, profile: 'desktop' }, ACCESS_REQUIRED_ERROR], [{ ...boatWire, ...none }, null],
  ];
  for (const [wire, error] of cases) {
    const result = await save(wire), label = JSON.stringify(wire);
    if (error) assert.equal(result, error, label); else assert.equal(typeof result, 'object', `${label}: ${result}`);
  }
  globalThis.window.__pandaosSeedTargets([]);
});

test('profile RAM badges: ~113 MB headless and ~176 MB desktop', () => {
  assert.deepEqual(PROFILES.map(item => [item.id, item.badges]), [
    ['headless', ['~113 MB RAM', 'Console']], ['desktop', ['~176 MB RAM', 'Wayland GUI']], ['server', ['Firecracker VMs', 'Needs KVM']],
  ]);
});

test('codepoint-safe labels: 60 emoji accepted, 61 refused, and toWire never splits a surrogate pair', () => {
  const panda = '🐼';
  assert.equal(panda.length, 2, 'an astral character is two UTF-16 units');
  for (const [count, message] of [[60, undefined], [61, 'Keep the name to 60 characters or fewer.']]) {
    assert.deepEqual([labelError(panda.repeat(count)), errors(boat({ label: panda.repeat(count) })).label], [message, message],
      String(count));
  }
  // Surrounding spaces are trimmed before counting.
  assert.equal(labelError(`  ${panda.repeat(60)}  `), undefined);
  const loneSurrogate = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/;
  for (const count of [61, 75, 120]) {
    const name = toWire(boat({ label: panda.repeat(count) })).name;
    assert.equal(name, panda.repeat(60), String(count));
    assert.doesNotMatch(name, loneSurrogate, String(count));
  }
  const mixed = toWire(boat({ label: `a${panda}`.repeat(40) })).name;
  assert.equal([...mixed].length, 60);
  assert.doesNotMatch(mixed, loneSurrogate);
});

test('boat URL authority and label character classes: triple slash and % in the authority are refused', async () => {
  const HOST_ERR = 'Use a host name like api.boat.example.com or an IP address in the URL.';
  for (const bad of ['https:///evil.com/api/v1', 'https:///@evil.com', 'https:////evil.com', 'http:///localhost:8080/api/v1',
    'https://ev%69l.com/api/v1', 'https://api.boat.example.com%2F@evil.com/api/v1', 'https://%61pi.boat.example.com']) {
    const message = boatUrlError(bad);
    assert.equal(typeof message, 'string', bad);
    assert.equal(errors(boat({ boatApiUrl: bad })).boatApiUrl, message, bad);
    assert.equal(typeof boatConnectError(bad), 'string', bad);
  }
  assert.equal(boatUrlError('https:///evil.com/api/v1'), HOST_ERR);
  assert.equal(boatUrlError('https://ev%69l.com/api/v1'), HOST_ERR);
  assert.equal(boatUrlError('https://@evil.com/api/v1'), 'Leave credentials out of the URL; paste the API key below.');
  assert.equal(boatUrlError('https://:@evil.com/api/v1'), 'Leave credentials out of the URL; paste the API key below.');
  assert.equal(boatUrlError('https://api.boat.example.com/api/v1'), undefined);
  const cf = ['­', '؀', '؜', '܏', '᠎', '​', '‌', '‍', '‎', '‏', '‪', '‮', '⁠', '⁦', '⁩', '﻿', '￹', '\u{110BD}', '\u{13430}', '\u{1D173}',
    '\u{E0001}', '\u{E0041}'];
  const zs = [' ', ' ', ' ', ' ', ' ', ' ', ' ', '　'];
  for (const ch of [...cf, ...zs]) {
    const label = `Home${ch}boat`;
    const hex = ch.codePointAt(0).toString(16);
    assert.equal(labelError(label), 'The name can’t contain invisible or text-direction characters.', hex);
    assert.equal(errors(boat({ label })).label, 'The name can’t contain invisible or text-direction characters.', hex);
    assert.equal(errors(target('connect', { label })).label, 'The name can’t contain invisible or text-direction characters.', hex);
  }
  for (const ch of cf) assert.match(ch, /\p{Cf}/u, ch.codePointAt(0).toString(16));
  for (const ch of zs) assert.match(ch, /\p{Zs}/u, ch.codePointAt(0).toString(16));
  // Plain ASCII space and visible non-ASCII letters stay fine.
  for (const ok of ['Home boat', 'Café boat', 'Lab 🐼', '東京 box']) assert.equal(labelError(ok), undefined, ok);
  // The browser preview's pandaos.rs stand-in refuses the same labels.
  const { invokePandaOs } = await previewHooks();
  globalThis.window.__pandaosSeedTargets([]);
  const save = async wire => { try { await invokePandaOs('pandaos_save_target', { target: wire }); return undefined; } catch (error) {
    return String(error?.message ?? error); } };
  for (const ch of ['‮', ' ', '\u{E0041}', '　']) assert.equal(typeof await save({ ...toWire(boat()), name: `Home${ch}boat` }), 'string',
    ch.codePointAt(0).toString(16));
  for (const bad of ['https:///evil.com/api/v1', 'https://ev%69l.com/api/v1']) assert.equal(typeof await save({ ...toWire(boat()),
    boatApiUrl: bad }), 'string', bad);
  globalThis.window.__pandaosSeedTargets([]);
});
const provider = (id, installed = true) => ({ id, name: id, installed });
function viewState(over = {}) {
  return {
    draft: target('connect'), modeChosen: false, step: 0, showErrors: false, walkthroughVisited: false, touched: new Set(),
      snapshot: undefined,
    loadError: '', loading: false, fleetError: '', remote: undefined, devices: [], boat: undefined, sshProbe: { running: false },
    boatProbe: { running: false }, sshPortRaw: '22', boatInlineUrl: undefined, boatBusy: false, boatError: '', boatUrlErr: '',
      boatKeyErr: '',
    os: 'macos', harness: '', launchMode: 'ask', providers: [], defaultProvider: 'claude', showAllHarnesses: false, saving: false,
    launching: false, wizardError: '', lockedHint: false, confirmRemove: '', pendingDiscard: null, activePhase: 0, signIn: undefined,
    signingIn: false, signInError: '', openUrlFailed: false, signInOrigin: 'hero', confirmBoatDisconnect: false,
      confirmBoatReplaceUrl: null,
    promptOpen: false, wrappedCode: new Set(), ...over,
  };
}
test('selectors: harness choice skips plans and uninstalled harnesses; launchState never falls back to Full access', () => {
  const providers = [provider('glm'), provider('codex', false), provider('cursor'), provider('claude'), provider('mimo')];
  assert.deepEqual(harnessesOf(viewState({ providers })).map(item => item.id), ['cursor', 'claude']);
  assert.equal(chosenHarness(viewState({ providers })), 'claude');
  assert.equal(chosenHarness(viewState({ providers, harness: 'cursor' })), 'cursor');
  assert.equal(chosenHarness(viewState({ providers, harness: 'codex', defaultProvider: 'codex' })), 'cursor');
  assert.equal(chosenHarness(viewState()), '');
  const { chosen, mode, blocked } = launchState(viewState({ providers, launchMode: 'full' }));
  assert.deepEqual({ chosen, mode, blocked }, { chosen: 'claude', mode: 'full', blocked: false });
  for (const mode of ['install-remote', 'install-usb']) for (const launchMode of ['ask', 'auto', 'full']) {
    for (const harness of ['claude', 'cursor']) {
      const launch = launchState(viewState({ providers, draft: target(mode), launchMode, harness }));
      const available = ['ask', 'auto', 'full'].filter(launch.available);
      assert.deepEqual([launch.chosen, available, launch.mode, launch.blocked], [harness, ['ask'], 'ask', harness === 'cursor'],
        [mode, launchMode, harness].join('/'));
    }
  }
  const boatLaunch = launchState(viewState({ providers, draft: boat(), launchMode: 'full' }));
  assert.deepEqual([boatLaunch.available('full'), boatLaunch.mode], [true, 'full']);
  const cursor = launchState(viewState({ providers, harness: 'cursor', launchMode: 'auto' }));
  assert.deepEqual([cursor.mode, cursor.blocked, cursor.available('auto'), cursor.available('full')], ['ask', false, false, true]);
  const none = launchState(viewState({ launchMode: 'auto' }));
  assert.deepEqual([none.chosen, none.mode, none.blocked], ['', 'auto', true]);
});
test('selectors: boat confirms on Auto and on Ask first with an unprompted harness', () => {
  const providers = [provider('future-agent'), provider('claude'), provider('codex'), provider('cursor')];
  const state = (harness, launchMode) => viewState({ draft: boat(), providers, harness, launchMode });
  assert.equal(launchState(state('future-agent', 'auto')).mode, 'auto');
  assert.equal(riskyAutoSend(state('future-agent', 'auto')), true);
  assert.equal(launchConfirmQuestion(state('future-agent', 'auto')),
    'Installs the boat CLI on this computer; future-agent may run commands without prompting.');
  assert.equal(launchState(state('claude', 'auto')).mode, 'auto');
  assert.equal(riskyAutoSend(state('claude', 'auto')), true);
  assert.equal(riskyAutoSend(state('claude', 'ask')), false);
  assert.equal(launchState(state('cursor', 'auto')).mode, 'ask');
  for (const harness of ['codex', 'cursor']) assert.equal(riskyAutoSend(state(harness, 'ask')), true, harness);
});

test('selectors: steps unlock in order, and unsaved/hasEdits/discardQuestion track the draft', () => {
  assert.deepEqual([unlocked(viewState(), 0), unlocked(viewState(), 1), unlocked(viewState({ modeChosen: true }), 2),
    unlocked(viewState({ modeChosen: true, draft: target('connect', { deviceName: '' }) }), 2)], [true, false, true, false]);
  const saved = { ...toWire({ ...target('connect', { deviceName: 'workbench' }), id: 's1' }), createdAt: 1, updatedAt: 2 };
  const other = { ...toWire({ ...target('connect', { deviceName: 'other' }), id: 's2' }), createdAt: 1, updatedAt: 2 };
  const snapshot = fromWireSnapshot({ sshInstalled: true, targets: [saved, other] });
  const clean = viewState({ snapshot, modeChosen: true, draft: fromWire(saved) });
  const edited = { ...clean, draft: { ...clean.draft, agentClis: ['codex'] } };
  assert.deepEqual([unsaved(clean), hasEdits(clean), unsaved(edited), hasEdits(edited)], [false, false, true, true]);
  assert.equal(unsaved(viewState()), true, 'a never-saved draft is unsaved');
  assert.equal(hasEdits(viewState({ modeChosen: true })), false);
  assert.equal(hasEdits(viewState({ modeChosen: true, step: 1 })), true);
  assert.equal(hasEdits(viewState({ modeChosen: true, touched: new Set(['deviceName']) })), true);
  assert.equal(discardQuestion(viewState(), { kind: 'fresh', back: 'x' }), 'Discard unsaved changes to this setup and start a new setup?');
  assert.equal(discardQuestion(edited, { kind: 'open', id: 's2', back: 'x' }), 'Discard unsaved changes to workbench and open other?');
  assert.equal(discardQuestion(edited, { kind: 'launch', id: 'gone', back: 'x' }),
    'Discard unsaved changes to workbench and launch that setup?');
});

test('discardQuestion: identical names add where each setup points; the same setup reloads', () => {
  const wire = (setup, id) => ({ ...toWire({ ...setup, id }), createdAt: 1, updatedAt: 2 });
  const snapshot = fromWireSnapshot({ sshInstalled: true, targets: [
    wire(target('connect', { deviceName: 'workbench' }), 's1'),
    wire(target('connect', { deviceName: 'Workbench', pandaConnect: false, t3Direct: true, sshHost: '[2001:db8::1]' }), 's2'),
    wire(target('connect', { deviceName: 'workbench', agentClis: [] }), 's3'),
    wire(boat({ label: 'Prod' }), 'b1'), wire(boat({ label: 'prod', boatApiUrl: 'https://api.other.example.com/api/v1' }), 'b2'),
  ] });
  const ask = (id, kind, other) => discardQuestion(viewState({ snapshot, modeChosen: true, draft: { ...snapshot.targets.find(item =>
    item.id === id), agentClis: ['codex'] } }), { kind, id: other, back: 'x' });
  assert.equal(ask('s1', 'open', 's2'), 'Discard unsaved changes to workbench and open Workbench (2001:db8::1)?');
  // The fleet subtitle never repeats the profile chip: s3 differs from s1 only by its (empty) agent CLI list.
  assert.equal(ask('s1', 'launch', 's3'), 'Discard unsaved changes to workbench and launch workbench (PandaCode Connect)?');
  assert.equal(ask('s1', 'open', 's1'), 'Discard unsaved changes to workbench and reload it?');
  assert.equal(ask('s1', 'launch', 's1'), 'Discard unsaved changes to workbench and launch its saved copy?');
  assert.equal(ask('b1', 'open', 'b2'), 'Discard unsaved changes to Prod and open prod (api.other.example.com)?');
  assert.equal(ask('b1', 'open', 's1'), 'Discard unsaved changes to Prod and open workbench?');
  // Never "…to X and open X?" with nothing telling them apart.
  for (const [from, to] of [['s1', 's2'], ['s1', 's3'], ['b1', 'b2']]) assert.match(ask(from, 'open', to), /\(.+\)\?$/, `${from}→${to}`);
});

test('canonical boat URLs: toWire and the preview store keep the same WHATWG form pandaos.rs stores', async () => {
  const cases = [['https://1.2.3/api/v1', 'https://1.2.0.3/api/v1'], ['https://api.example.com/', 'https://api.example.com'],
    ['HTTPS://Boat.Example.COM:443/', 'https://boat.example.com'],
    [' https://API.Example.com/api/v1 ', 'https://api.example.com/api/v1'], ['https://boat.example.com/a/../api/v1',
      'https://boat.example.com/api/v1'], ['http://[0:0::1]:9000/', 'http://[::1]:9000']];
  const { invokePandaOs } = await previewHooks();
  globalThis.window.__pandaosSeedTargets([]);
  try {
    for (const [raw, canonical] of cases) {
      assert.equal(toWire(boat({ boatApiUrl: raw })).boatApiUrl, canonical, `toWire ${raw}`);
      assert.equal(toWire(boat({ boatApiUrl: canonical })).boatApiUrl, canonical, `stable ${canonical}`);
      const { saved } = await invokePandaOs('pandaos_save_target', { target: { ...toWire(boat()), boatApiUrl: raw } });
      assert.equal(saved.boatApiUrl, canonical, `preview ${raw}`);
      // A canonically stored URL never reads as an unsaved edit of the same typed URL.
      assert.equal(unsaved(viewState({ snapshot: fromWireSnapshot({ targets: [saved] }), draft: { ...fromWire(saved), boatApiUrl: raw } })),
        false, raw);
    }
  } finally { globalThis.window.__pandaosSeedTargets([]); }
  // Other modes never carry a boat URL.
  assert.equal(toWire(remote({ boatApiUrl: 'https://1.2.3/api/v1' })).boatApiUrl, '');
});

test('selectors: field errors show once touched; devices, boat matching and live context', () => {
  const draft = target('connect', { deviceName: '' });
  assert.equal(fieldError(viewState({ draft }), 'deviceName'), '');
  assert.equal(fieldError(viewState({ draft, touched: new Set(['deviceName']) }), 'deviceName'), 'Enter a device name.');
  assert.equal(fieldError(viewState({ draft, showErrors: true }), 'deviceName'), 'Enter a device name.');
  assert.equal(fieldError(viewState({ boatUrlErr: 'Connect failed' }), 'boatApiUrl'), 'Connect failed');
  assert.deepEqual([accessOnly({ access: ACCESS_REQUIRED_ERROR }), accessOnly({ access: ACCESS_REQUIRED_ERROR, deviceName: 'x' })], [true,
    false]);
  assert.deepEqual([invalidMessageFor({ access: ACCESS_REQUIRED_ERROR }), invalidMessageFor({ deviceName: 'x' })], [ACCESS_REQUIRED_ERROR,
    'Fix the highlighted fields to continue.']);
  const devices = [
    { name: 'Workbench', platform: 'linux', current: false, online: true, host: true },
    { name: 'workbench', platform: 'macOS', current: false, online: true, host: true },
    { name: 'laptop', platform: 'linux', current: true, online: true, host: true },
    { name: 'nix', platform: 'NixOS', current: false, online: false, host: true },
  ];
  const s = viewState({ devices, remote: { signedIn: true }, boat: { provider: 'boat', connected: true, detail: null,
    apiUrl: 'https://api.boat.example.com/api/v1' } });
  assert.deepEqual(linuxDevices(s).map(item => item.name), ['Workbench', 'nix']);
  assert.equal(matchedDevice(s, target('connect', { deviceName: ' workbench ' })).platform, 'linux');
  assert.deepEqual(liveContext(s, target('connect', { deviceName: 'workbench' })), { remoteSignedIn: true, matchedDeviceOnline: true,
    boatConnected: false });
  assert.equal(boatMatchesUrl(viewState({ boat: { ...s.boat, connected: false } }), s.boat.apiUrl), false);
  assert.deepEqual([boat(), remote(), target('connect')].map(setup => boatMatchesTarget(s, setup)), [true, true, false]);
  assert.deepEqual([defaultBoatUrl(remote()), defaultBoatUrl(target('connect'))], ['https://api.boat.example.com/api/v1', '']);
  assert.equal(connectUrl(viewState({ draft: boat() })), 'https://api.boat.example.com/api/v1');
  assert.deepEqual([signInPlace(viewState({ signInOrigin: 'guide', step: 2 })), signInPlace(viewState({ signInOrigin: 'guide', step: 1 }))],
    ['guide', 'hero']);
  assert.deepEqual([signInActive(viewState()), signInActive(viewState({ signInError: 'x' }))], [false, true]);
});

test('boat matching normalizes case and trailing slashes while preserving the API base path', () => {
  const s = viewState({ boat: { provider: 'boat', connected: true, apiUrl: 'https://proxy.example/team-a/api/v1' } });
  for (const url of ['https://proxy.example/team-a/api/v1/', 'https://PROXY.EXAMPLE/team-a/api/v1/']) {
    assert.equal(boatMatchesUrl(s, url), true, url);
  }
  for (const url of ['https://proxy.example/team-b/api/v1', 'https://proxy.example/api/v1']) {
    assert.equal(boatMatchesUrl(s, url), false, url);
  }
});
test('same-host boat replacements and status identify both API paths', () => {
  const a = 'https://proxy.example/team-a/api/v1', b = 'https://proxy.example/team-b/api/v1';
  const current = 'proxy.example/team-a/api/v1', next = 'proxy.example/team-b/api/v1';
  const state = viewState({ draft: boat({ boatApiUrl: b }), boat: { connected: true, apiUrl: a }, confirmBoatReplaceUrl: b });
  assert.deepEqual([boatEndpointLabel(a, b), boatEndpointLabel(b, a)], [current, next]);
  const targets = [a, b].map(boatApiUrl => boat({ boatApiUrl }));
  assert.deepEqual(targets.map(targetSubtitle), [current, next]);
  assert.deepEqual(targets.map(setup => launchSummaryRows(setup, 'Saved')[1]), [['API host', current], ['API host', next]]);
  const markup = boatFormMarkup(boatFormView(state, false), () => '');
  assert.ok(markup.includes('Replace connection to ' + current + ' with ' + next + '?'));
  assert.ok(markup.includes('PandaCode is currently connected to ' + current + '.'));
});
test('remote server form and checklist both match the setup API despite an edited inline URL', () => {
  const draft = remote(), boatInlineUrl = 'https://proxy.example/team-a/api/v1';
  for (const [apiUrl, expected] of [[defaultBoatUrl(draft), true], [boatInlineUrl, false]]) {
    const s = viewState({ draft, boatInlineUrl, boat: { provider: 'boat', connected: true, apiUrl } });
    const form = boatFormView(s, false), checklist = buildChecklist(draft, liveContext(s, draft));
    assert.equal(form.url, boatInlineUrl);
    assert.deepEqual([boatMatchesTarget(s, draft), form.matched, checklist.find(step => step.id === 'boat-connect').done],
      [expected, expected, expected]);
  }
});
test('names and summaries: titles, subtitles, access and the Launch rows', () => {
  assert.deepEqual([target('connect'), remote(), remote({ deviceName: 'srv' }), remote({ deviceName: ' ' }), boat(),
    boat({ label: ' Prod ' }), boat({ boatApiUrl: '' }),
    target('connect', { label: ' Lab ', deviceName: '' }), target('connect', { deviceName: '' })].map(targetTitle),
  ['pandaos', 'pandaos', 'srv', '203.0.113.10', 'api.boat.example.com', 'Prod', 'boat server', 'Lab', 'PandaOS box']);
  assert.equal(targetSubtitle(remote({ deviceName: 'srv' })), 'root@203.0.113.10 · kexec · api.boat.example.com');
  assert.equal(targetSubtitle(remote({ installMethod: 'iso', profile: 'headless', sshUser: '' })), 'root@203.0.113.10 · ISO');
  assert.equal(targetSubtitle(target('install-remote')), 'No host yet · kexec');
  assert.equal(targetSubtitle(boat({ label: 'Prod' })), 'https://api.boat.example.com');
  assert.equal(accessSummary(target('connect', { t3Connect: true })), 'PandaCode Connect, T3 Code Connect');
  assert.equal(accessSummary(target('connect', { pandaConnect: false })), 'None');
  assert.equal(targetSubtitle(target('connect')), 'PandaCode Connect · 1 agent CLI');
  assert.equal(targetSubtitle(target('connect', { pandaConnect: false, t3Direct: true, sshHost: '[2001:db8::1]', agentClis: [] })),
    'Direct T3 (2001:db8::1)');
  assert.equal(targetSubtitle(target('connect', { pandaConnect: false, agentClis: [] })), 'No access channel');
  assert.equal(targetSubtitle(target('install-usb')), 'USB · PandaCode Connect');
  assert.equal(targetSubtitle(target('install-usb', { profile: 'server' })), 'USB · No domain yet');
  assert.equal(targetSubtitle(boat({ boatApiUrl: '' })), 'No API URL');
  assert.deepEqual(launchSummaryRows(boat(), 'Saved'), [['Setup', 'Connect a PandaOS boat microVM server'], ['API host', 'api.boat.example.com'], ['Key', 'Saved']]);
  assert.deepEqual(launchSummaryRows(remote({ agentClis: ['codex', 'claude-code'] }), ''), [
    ['Setup', 'Install on a remote server with an agent'], ['Target', 'root@203.0.113.10:22'], ['Profile', 'Self-hosted boat server'],
    ['Access', 'PandaCode Connect'], ['Agent CLIs', 'Claude Code, Codex'], ['API host', 'api.boat.example.com'],
  ]);
  assert.deepEqual(launchSummaryRows(target('connect', { agentClis: [] }), '').at(-1), ['Agent CLIs', 'None']);
  assert.deepEqual(launchSummaryRows(remote({ installMethod: 'iso', sshHost: '' }), '')[1], ['Target', 'Provider console (live ISO)']);
  assert.deepEqual([plural(1, 'step'), plural(3, 'step'), sameName(' Box ', 'box')], ['1 step', '3 steps', true]);
  assert.equal(T3_ACCESS_NOTE, 'Requires PandaOS with T3 Code (newer than v0.2.0; walkthrough includes the update step)');
  assert.doesNotMatch(T3_ACCESS_NOTE, /[0-9a-f]{7}/);
});
