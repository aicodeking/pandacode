import test from 'node:test';
import assert from 'node:assert/strict';
import { register } from 'node:module';
// The wizard modules import siblings without an extension, as Vite resolves them: let Node do the same.
register('data:text/javascript,' + encodeURIComponent(`export async function resolve(spec, ctx, next) {
  if (spec.endsWith('.svg?raw')) return next("data:text/javascript,export default %27%27", ctx);
  if (/^\\.\\.?\\//.test(spec) && !/\\.[cm]?[jt]s$/.test(spec)) { try { return await next(spec + '.ts', ctx); } catch {} }
  return next(spec, ctx);
}`));

/* The server's own relay (`services.pandacode-host.relay = "self"`) in the PandaOS wizard: one constant,
 * OWN_RELAY_MIN_PANDAOS, gates it. While the setup's pinned PandaOS predates it the Access card is off and disabled with
 * the reason, nothing stores it as on, and no walkthrough step ever emits `relay = "self"`. Once the pin reaches it,
 * the card, the stored flag, validation and the walkthrough steps all turn on. Both paths are covered here. */
const {
  ACCESS_REQUIRED_ERROR, OWN_RELAY_MIN_PANDAOS, PANDAOS_PIN_HISTORY, PANDAOS_T3_SHA, PANDAOS_V0_2_0_SHA, defaultTarget, ownRelayGateNote,
  ownRelayOn, ownRelayReady, pinnedRevision, revisionAtLeast, toWire, fromWire, validateTarget,
  buildSetupCommands, OWN_RELAY_COMMAND, OWN_RELAY_LINE,
} = await import('../src/pandaos-model.ts');
const { boxChoicesHtml } = await import('../src/pandaos-wizard-markup.ts');

const icon = name => `<i data-icon="${name}"></i>`;
const target = (mode, over = {}) => ({ ...defaultTarget(mode), ...over });
const ownRelayOnly = (mode = 'connect', over = {}) => target(mode, { pandaConnect: false, ownRelay: true, ...over });
const SELF = 'relay = "self"';
const OSES = ['macos', 'linux', 'windows'];
const OWN_IDS = ['own-relay', 'own-relay-verify', 'own-relay-connect'];
/** Every box setup the wizard makes, with the own relay chosen. */
const everyOwnRelaySetup = () => [
  ownRelayOnly('connect'), ownRelayOnly('connect', { t3Connect: true }), ownRelayOnly('connect', { t3Direct: true, sshHost: 'box.example.com' }),
  ownRelayOnly('install-remote', { sshHost: '203.0.113.10', domain: 'boat.example.com' }),
  ownRelayOnly('install-remote', { sshHost: '203.0.113.10', profile: 'headless', installMethod: 'iso' }),
  ownRelayOnly('install-usb', { profile: 'headless' }), ownRelayOnly('install-usb', { domain: 'boat.example.com' }),
];
const emitsSelf = (setup, os, min) => buildSetupCommands(setup, os, min).some(block => `${block.command}\n${block.detail}`.includes(SELF));
const ownCard = html => html.match(/<label class="pandaos-toggle-card[^"]*" for="pandaos-ownRelay">[\s\S]*?<\/label>/)?.[0] ?? '';

test('revisions compare by their place in the pin history; no minimum or an unknown commit is never new enough', () => {
  assert.deepEqual(PANDAOS_PIN_HISTORY, [PANDAOS_V0_2_0_SHA, PANDAOS_T3_SHA]);
  assert.equal(revisionAtLeast(PANDAOS_T3_SHA, null), false);
  assert.equal(revisionAtLeast(PANDAOS_V0_2_0_SHA, PANDAOS_V0_2_0_SHA), true);
  assert.equal(revisionAtLeast(PANDAOS_T3_SHA, PANDAOS_V0_2_0_SHA), true);
  assert.equal(revisionAtLeast(PANDAOS_V0_2_0_SHA, PANDAOS_T3_SHA), false);
  assert.equal(revisionAtLeast('f'.repeat(40), PANDAOS_V0_2_0_SHA), false, 'an unknown pin');
  assert.equal(revisionAtLeast(PANDAOS_T3_SHA, 'f'.repeat(40)), false, 'an unknown minimum');
  assert.equal(pinnedRevision(target('connect')), PANDAOS_V0_2_0_SHA);
  assert.equal(pinnedRevision(target('connect', { t3Direct: true })), PANDAOS_T3_SHA);
  assert.equal(pinnedRevision(target('boat-server', { t3Connect: true })), PANDAOS_V0_2_0_SHA);
});

test('today: no pinned PandaOS ships relay.nix yet, so the own relay is gated for every setup', () => {
  // When PandaOS ships it, OWN_RELAY_MIN_PANDAOS names that commit and this test is the one to update.
  assert.equal(OWN_RELAY_MIN_PANDAOS, null);
  for (const setup of everyOwnRelaySetup()) assert.equal(ownRelayReady(setup), false, setup.mode);
});

test('gated: the card is off, disabled and says why, naming the pin without a commit id', () => {
  for (const [setup, pin] of [[ownRelayOnly('connect'), 'v0.2.0'], [ownRelayOnly('connect', { t3Connect: true }), 'the T3 Code build after v0.2.0']]) {
    const card = ownCard(boxChoicesHtml(setup, '', icon, null));
    assert.ok(card, 'the own-relay card is always shown');
    assert.match(card, /class="pandaos-toggle-card is-gated"/);
    assert.match(card, / disabled>/);
    assert.doesNotMatch(card, /checked/, 'never shown as on, even when the draft says so');
    assert.doesNotMatch(card, /aria-invalid/, 'a disabled switch is not part of the access error');
    const note = `Needs a newer PandaOS release than ${pin}; PandaCode Connect works today.`;
    assert.equal(ownRelayGateNote(setup), note);
    assert.ok(card.includes(`<small id="pandaos-ownRelay-note">${note}</small>`), card);
    assert.match(card, /aria-describedby="pandaos-ownRelay-note"/);
    assert.doesNotMatch(card, /[0-9a-f]{7}/, 'no commit ids in user-facing copy');
  }
});

test('gated: relay = "self" is never emitted, stored or counted as a way in', () => {
  for (const setup of everyOwnRelaySetup()) {
    for (const os of OSES) {
      assert.equal(emitsSelf(setup, os, null), false, `${setup.mode} ${os}`);
      const ids = buildSetupCommands(setup, os, null).map(block => block.id);
      assert.deepEqual(ids.filter(id => OWN_IDS.includes(id)), [], `${setup.mode} ${os}`);
    }
    assert.equal(ownRelayOn(setup, null), false);
    assert.equal(toWire(setup, null).ownRelay, false, setup.mode);
  }
  assert.equal(validateTarget(ownRelayOnly('connect'), null).errors.access, ACCESS_REQUIRED_ERROR);
  // The default (today's constant) behaves the same.
  assert.equal(toWire(ownRelayOnly('connect')).ownRelay, false);
  assert.equal(emitsSelf(ownRelayOnly('connect'), 'macos'), false);
});

test('the default gate and the walkthrough always agree: relay = "self" appears only where the pin is ready', () => {
  for (const setup of [...everyOwnRelaySetup(), target('connect'), target('boat-server', { ownRelay: true, boatApiUrl: 'https://api.boat.example.com' })]) {
    for (const os of OSES) assert.equal(emitsSelf(setup, os), ownRelayOn(setup), `${setup.mode} ${os}`);
  }
});

test('enabled: once the pin reaches the minimum, the card turns on, is stored and counts as a way in', () => {
  const min = PANDAOS_V0_2_0_SHA, setup = ownRelayOnly('connect');
  assert.equal(ownRelayReady(setup, min), true);
  const card = ownCard(boxChoicesHtml(setup, '', icon, min));
  assert.doesNotMatch(card, /disabled|is-gated/);
  assert.match(card, /data-toggle="ownRelay" checked>|data-toggle="ownRelay"\s+checked>/);
  assert.match(card, /No GitHub: connect over SSH and approve in the browser/);
  assert.doesNotMatch(ownCard(boxChoicesHtml({ ...setup, ownRelay: false }, '', icon, min)), /checked/);
  assert.equal(toWire(setup, min).ownRelay, true);
  assert.equal(fromWire({ ...toWire(setup, min), id: 'a', createdAt: 1, updatedAt: 1 }).ownRelay, true);
  assert.equal(fromWire({ ...toWire(setup, min), id: 'a', ownRelay: undefined }).ownRelay, false, 'an older record loads it as off');
  assert.equal(validateTarget(setup, min).valid, true, JSON.stringify(validateTarget(setup, min).errors));
});

test('enabled: the walkthrough turns the relay on, checks it and connects this computer, instead of the GitHub sign-in', () => {
  const min = PANDAOS_V0_2_0_SHA;
  for (const setup of everyOwnRelaySetup()) {
    for (const os of OSES) {
      const blocks = buildSetupCommands(setup, os, min);
      const ids = blocks.map(block => block.id);
      for (const id of OWN_IDS) assert.ok(ids.includes(id), `${setup.mode} ${os} has ${id}`);
      assert.ok(!ids.includes('panda-connect') && !ids.includes('local-connect'), 'no PandaCode Connect sign-in beside the own relay');
      assert.equal(ids.indexOf('own-relay') + 1, ids.indexOf('own-relay-verify'));
      const own = blocks.find(block => block.id === 'own-relay');
      assert.equal(own.audience, 'box');
      assert.equal(own.phase, 'Connect');
      assert.equal(own.command, OWN_RELAY_COMMAND);
    }
  }
  // PandaOS's own switch does the edit, the build check, the rebuild and the restore on failure: no hand-made sed here.
  assert.equal(OWN_RELAY_COMMAND, 'sudo panda-connect own-relay on');
  assert.ok(OWN_RELAY_LINE.includes(SELF));
  const own = buildSetupCommands(ownRelayOnly('connect'), 'macos', min).find(block => block.id === 'own-relay');
  assert.ok(own.detail.includes(OWN_RELAY_LINE.trim()));
  assert.match(own.detail, /PandaCode Connect › Turn on own relay/);
  assert.match(own.detail, /extra\.nix\.before-own-relay/);
  assert.match(own.detail, /if the rebuild fails, the earlier extra\.nix is put back/);
  assert.doesNotMatch(own.command, /sed|tee|nixos-rebuild/);
  // An installed remote box is reached as panda on port 22, whatever the installer's root login was.
  const remote = buildSetupCommands(ownRelayOnly('install-remote', { sshHost: '203.0.113.10', sshUser: 'root', sshPort: 2222, domain: 'boat.example.com' }), 'macos', min);
  const connect = remote.find(block => block.id === 'own-relay-connect');
  assert.match(connect.detail, /host 203\.0\.113\.10, user panda, port 22\./);
  assert.match(connect.detail, /same key fingerprint as the Connect to PandaOS dialog/);
  assert.match(connect.detail, /No code is needed over SSH\./);
  assert.equal(connect.audience, 'local');
  const existing = buildSetupCommands(ownRelayOnly('connect'), 'macos', min).find(block => block.id === 'own-relay-connect');
  assert.match(existing.detail, /host <server address>, user panda, port 22\./);
});

test('enabled for one pin only: a T3-only minimum leaves v0.2.0 setups gated', () => {
  const min = PANDAOS_T3_SHA;
  assert.equal(ownRelayReady(ownRelayOnly('connect'), min), false);
  assert.equal(ownRelayReady(ownRelayOnly('connect', { t3Connect: true }), min), true);
  assert.equal(emitsSelf(ownRelayOnly('connect'), 'linux', min), false);
  assert.equal(emitsSelf(ownRelayOnly('connect', { t3Connect: true }), 'linux', min), true);
  assert.equal(ownRelayReady(target('boat-server', { ownRelay: true }), PANDAOS_V0_2_0_SHA), false, 'never for a boat server');
});

test('the preview store mirrors pandaos.rs: ownRelay is a known field and a way to reach a connect box', async () => {
  globalThis.window ??= {};
  const preview = await import('../src/preview-pandaos.ts');
  preview.installPandaOsHooks();
  const wire = { ...toWire(ownRelayOnly('connect'), PANDAOS_V0_2_0_SHA) };
  const { saved } = await preview.invokePandaOs('pandaos_save_target', { target: wire });
  assert.equal(saved.ownRelay, true);
  await assert.rejects(preview.invokePandaOs('pandaos_save_target', { target: { ...wire, ownRelay: false } }), new RegExp(ACCESS_REQUIRED_ERROR));
  await assert.rejects(preview.invokePandaOs('pandaos_save_target', { target: { ...wire, ownRelay: 'yes' } }));
});
