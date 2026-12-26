import test from 'node:test';
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';

// The pure parts of the updater: modes, when a downloaded update may restart the app, and what About says.
const { readyToRestart, restartNow, downloadsOnItsOwn, parseUpdateMode, updatePrompt, describeUpdate, CHECK_EVERY, IDLE_BEFORE_RESTART } = await import('../src/app-updates-policy.ts');

async function desktop(t, candidate = null, call = async () => false, firstFrame = Promise.resolve(), host = {}) {
  t.mock.timers.enable({ apis: ['Date', 'setTimeout', 'setInterval'], now: 1_000_000 });
  const globals = {
    window: { setTimeout, clearTimeout, setInterval: t.mock.fn(setInterval), clearInterval },
    localStorage: { getItem: () => null, setItem() {} },
    addEventListener(name, listener) { if (name === "keydown") window.input = listener; }, candidate, updaterCall: call,
  };
  for (const [key, value] of Object.entries(globals)) {
    const original = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, { value, configurable: true, writable: true });
    t.after(() => { if (original) Object.defineProperty(globalThis, key, original); else delete globalThis[key]; });
  }
  const stubs = {
    './bridge': 'export const nativeDesktop = true, preview = false, call = (...args) => globalThis.updaterCall(...args);',
    '@tauri-apps/api/app': 'export const getVersion = async () => "1";',
    '@tauri-apps/api/core': 'export class Channel {}',
    './project-links': 'export const PROJECT_LINKS = {};',
    '@tauri-apps/plugin-updater': 'export const check = async () => globalThis.candidate;',
  };
  const hooks = registerHooks({
    resolve(name, context, next) {
      if (context.parentURL?.endsWith('/src/app-updates.ts')) {
        if (Object.hasOwn(stubs, name)) return { url: `data:text/javascript,${encodeURIComponent(stubs[name])}`, shortCircuit: true };
        if (name.startsWith('./')) return next(`${name}.ts`, context);
      }
      return next(name, context);
    },
  });
  t.after(() => hooks.deregister());
  const { startAppUpdates } = await import('../src/app-updates.ts');
  return startAppUpdates({ firstFrame, busy: () => false, notify: () => assert.fail('unexpected notification'), ...host });
}

test('a phone claim leaves the desktop ready for the next regular retry', async t => {
  let phone = true, installs = 0, attempts = 0, downloads = 0;
  const candidate = { rid: 7, version: '2', async download() {}, async install() { installs++; } };
  const updates = await desktop(t, candidate, async (command, args) => {
    if (command === 'app_update_install_supported') return true;
    if (command === 'app_update_download') { downloads++; assert.equal(args.rid, 7); return 8; }
    if (command === 'app_update_install') {
      assert.equal(args.rid, 8);
      attempts++;
      if (phone) return false;
      installs++;
      return true;
    }
  });
  await updates.check();
  assert.equal(updates.state.kind, 'ready');
  await Promise.all([updates.restart(), updates.restart()]);
  assert.equal(installs, 0);
  assert.equal(updates.state.kind, 'ready');
  t.mock.timers.tick(29_999);
  assert.equal(attempts, 1);
  phone = false;
  t.mock.timers.tick(1);
  assert.deepEqual([attempts, installs, downloads], [2, 1, 1]);
  assert.equal(updates.state.kind, 'installing');
});

test('refused automatic installs still wait for idle after new input', async t => {
  let attempts = 0;
  const updates = await desktop(t, { rid: 1, version: '2' }, async command => {
    if (command === 'app_update_install_supported') return true;
    if (command === 'app_update_download') return 2;
    if (command === 'app_update_install') { attempts++; return false; }
  });
  await updates.check();
  t.mock.timers.tick(IDLE_BEFORE_RESTART + 30_000);
  await Promise.resolve();
  assert.equal(attempts, 1);
  assert.equal(updates.state.kind, 'ready');
  window.input();
  t.mock.timers.tick(30_000);
  assert.equal(attempts, 1);
});

test('an install says whether the user asked for it', async t => {
  const automatic = [];
  const updates = await desktop(t, { rid: 1, version: '2' }, async (command, args) => {
    if (command === 'app_update_install_supported') return true;
    if (command === 'app_update_download') return 2;
    if (command === 'app_update_install') { automatic.push(args.automatic); return false; }
  });
  await updates.check();
  t.mock.timers.tick(IDLE_BEFORE_RESTART + 30_000);
  await Promise.resolve();
  assert.deepEqual(automatic, [true]);
  await updates.restart();
  assert.deepEqual(automatic, [true, false]);
});

test('a press while agents work still counts as the user\'s own when the timer installs', async t => {
  const automatic = [];
  let busy = true;
  const updates = await desktop(t, { rid: 1, version: '2' }, async (command, args) => {
    if (command === 'app_update_install_supported') return true;
    if (command === 'app_update_download') return 2;
    if (command === 'app_update_install') { automatic.push(args.automatic); return true; }
  }, Promise.resolve(), { busy: () => busy, notify() {} });
  await updates.check();
  await updates.restart();
  assert.deepEqual(automatic, []);
  busy = false;
  t.mock.timers.tick(30_000);
  assert.deepEqual(automatic, [false]);
});

test('a refused download stays ready while the page looks for a newer version', async t => {
  const downloads = [], installs = [];
  const updates = await desktop(t, { rid: 1, version: '2' }, async (command, args) => {
    if (command === 'app_update_install_supported') return true;
    if (command === 'app_update_download') { downloads.push([args.rid, args.replaces]); return args.rid * 10; }
    if (command === 'app_update_install') { installs.push(args.rid); return args.rid !== 10; }
  });
  await updates.check();
  const seen = [];
  updates.subscribe(() => seen.push(updates.state.kind));
  await updates.check();
  assert.deepEqual([seen, downloads], [[], [[1, null]]], 'the same version changes nothing');
  globalThis.candidate = null;
  await updates.check();
  assert.equal(updates.state.kind, 'ready');
  globalThis.candidate = { rid: 3, version: '3' };
  t.mock.timers.tick(CHECK_EVERY);
  await Promise.resolve(); // the refused attempt of the same tick
  await Promise.resolve();
  t.mock.timers.tick(1);
  assert.equal(updates.state.kind, 'ready');
  await updates.check();
  assert.deepEqual(updates.state, { kind: 'ready', version: '3' });
  assert.deepEqual(downloads, [[1, null], [3, 10]], 'the new download frees the old one');
  t.mock.timers.tick(30_000);
  assert.equal(installs.at(-1), 30);
});

test('a check never replaces the download the user asked to install', async t => {
  let downloads = 0;
  const updates = await desktop(t, { rid: 1, version: '2' }, async command => {
    if (command === 'app_update_install_supported') return true;
    if (command === 'app_update_download') { downloads++; return 2; }
    if (command === 'app_update_install') return false;
  });
  await updates.check();
  globalThis.candidate = { rid: 3, version: '3' };
  const check = updates.check();
  await updates.restart();
  await check;
  assert.deepEqual([updates.state, downloads], [{ kind: 'ready', version: '2' }, 1]);
});

test('the idle automatic updater sleeps between release checks', async t => {
  const updates = await desktop(t);
  assert.equal(updates.mode, 'automatic');
  assert.equal(window.setInterval.mock.callCount(), 0);
  t.mock.timers.tick(29_999);
  assert.equal(updates.state.kind, 'idle');
  t.mock.timers.tick(1);
  assert.equal(updates.state.kind, 'checking');
  await updates.check();
  const first = updates.state;
  assert.equal(first.kind, 'current');

  t.mock.timers.tick(CHECK_EVERY - 1);
  assert.equal(updates.state, first);
  t.mock.timers.tick(1);
  assert.equal(updates.state.kind, 'checking');
  await updates.check();
  assert.equal(updates.state.checkedAt, first.checkedAt + CHECK_EVERY);
  assert.equal(window.setInterval.mock.callCount(), 0);

  updates.setMode('off');
  const last = updates.state;
  t.mock.timers.tick(CHECK_EVERY);
  assert.equal(updates.state, last);
});

test('a page without its first usable frame checks and restarts only on request', async t => {
  const frame = Promise.withResolvers(), attempts = [];
  const updates = await desktop(t, { rid: 1, version: '2' }, async command => {
    if (command === 'app_update_install_supported') return true;
    if (command === 'app_update_download') return 2;
    if (command === 'app_update_install') { attempts.push(command); return false; }
  }, frame.promise);
  // Native owns the update of a page that never finishes loading (page_fallback.rs).
  t.mock.timers.tick(CHECK_EVERY * 2);
  assert.equal(updates.state.kind, 'idle');
  // A check from Settings still works, but the page never restarts by itself.
  await updates.check();
  assert.equal(updates.state.kind, 'ready');
  t.mock.timers.tick(IDLE_BEFORE_RESTART * 5);
  assert.deepEqual(attempts, []);
  await updates.restart();
  assert.equal(attempts.length, 1);
});

test('automatic checks and restarts start with the first usable frame', async t => {
  const frame = Promise.withResolvers();
  let attempts = 0;
  const updates = await desktop(t, { rid: 1, version: '2' }, async command => {
    if (command === 'app_update_install_supported') return true;
    if (command === 'app_update_download') return 2;
    if (command === 'app_update_install') { attempts++; return false; }
  }, frame.promise);
  t.mock.timers.tick(IDLE_BEFORE_RESTART);
  assert.equal(updates.state.kind, 'idle');
  frame.resolve();
  await frame.promise;
  await Promise.resolve();
  t.mock.timers.tick(29_999);
  assert.equal(updates.state.kind, 'idle');
  t.mock.timers.tick(1);
  assert.equal(updates.state.kind, 'checking');
  await updates.check();
  assert.equal(updates.state.kind, 'ready');
  t.mock.timers.tick(30_000);
  await Promise.resolve();
  assert.equal(attempts, 1);
});

test('the page hands over its first frame where boot_painted is sent', async () => {
  const { readFileSync } = await import('node:fs');
  const main = readFileSync(new URL('../src/main.ts', import.meta.url), 'utf8');
  assert.match(main, /startAppUpdates\(\{ firstFrame,/);
  assert.match(main, /markStartupFrame\(\);\n[^\n]*requestAnimationFrame\(\(\) => window\.setTimeout\(markFirstFrame, 0\)\);/);
  assert.equal(main.match(/setTimeout\(markFirstFrame/g).length, 1);
});

test('native learns the update setting at launch and on every change', async t => {
  const modes = [];
  const updates = await desktop(t, null, async (command, args) => {
    if (command === 'app_update_publish') modes.push(args.mode);
    return true;
  });
  await updates.check();
  assert.deepEqual([...new Set(modes)], ['automatic']);
  updates.setMode('off');
  assert.equal(modes.at(-1), 'off');
  updates.setMode('notify');
  assert.equal(modes.at(-1), 'notify');
  await updates.check();
});

test('a downloaded update restarts only when no agent works and the user stepped away', () => {
  const now = 10_000_000;
  assert.equal(readyToRestart(false, now - IDLE_BEFORE_RESTART, now), true);
  assert.equal(readyToRestart(false, now - IDLE_BEFORE_RESTART + 1, now), false);
  assert.equal(readyToRestart(true, now - 60 * 60_000, now), false);
});

test('the old boolean preference keeps its behavior', () => {
  assert.equal(parseUpdateMode(null), 'automatic');
  assert.equal(parseUpdateMode('on'), 'automatic');
  assert.equal(parseUpdateMode('off'), 'off');
  assert.equal(parseUpdateMode('notify'), 'notify');
  assert.equal(parseUpdateMode('automatic'), 'automatic');
  assert.equal(parseUpdateMode('junk'), 'automatic');
});

test('only Automatic on an installable copy downloads by itself', () => {
  assert.equal(downloadsOnItsOwn('automatic', true), true);
  assert.equal(downloadsOnItsOwn('automatic', false), false);
  assert.equal(downloadsOnItsOwn('notify', true), false);
  assert.equal(downloadsOnItsOwn('off', true), false);
});

test('Notify me restarts only after Install and restart, and never over a running agent', () => {
  const now = 10_000_000, idle = now - IDLE_BEFORE_RESTART, active = now;
  assert.equal(restartNow('notify', false, false, idle, now), false);
  assert.equal(restartNow('notify', true, false, active, now), true);
  assert.equal(restartNow('notify', true, true, idle, now), false);
  assert.equal(restartNow('automatic', false, false, idle, now), true);
  assert.equal(restartNow('automatic', false, false, active, now), false);
  assert.equal(restartNow('automatic', true, true, idle, now), false);
  assert.equal(restartNow('off', false, false, idle, now), false);
});

test('the header prompt offers Install and restart / Later until dismissed', () => {
  const available = { kind: 'available', version: '0.3.40' };
  assert.deepEqual(updatePrompt(available, true, null), { label: 'Install and restart', title: 'PandaCode 0.3.40 is available. Installs when your agents are done.', later: true });
  assert.equal(updatePrompt(available, true, '0.3.40'), null);
  assert.ok(updatePrompt(available, true, '0.3.39'));
  assert.match(updatePrompt(available, false, null).title, /GitHub Releases/);
  assert.equal(updatePrompt({ kind: 'ready', version: '0.3.40' }, true, '0.3.40').label, 'Restart to update');
  assert.equal(updatePrompt({ kind: 'checking' }, true, null), null);
});

test('About explains each state in one line', () => {
  const now = Date.parse('2026-10-18T12:00:00Z');
  assert.equal(describeUpdate({ kind: 'current', checkedAt: now - 5 * 60_000 }, 'automatic', now), 'Up to date · checked 5m ago');
  assert.equal(describeUpdate({ kind: 'downloading', version: '0.3.1', percent: 42 }, 'automatic'), 'Downloading 0.3.1 · 42%');
  assert.match(describeUpdate({ kind: 'ready', version: '0.3.1' }, 'automatic'), /^0\.3\.1 is ready\. PandaCode restarts when your agents are done/);
  assert.equal(describeUpdate({ kind: 'ready', version: '0.3.1' }, 'notify'), '0.3.1 is ready. Restart to finish.');
  assert.equal(describeUpdate({ kind: 'idle' }, 'off'), 'Automatic updates are off.');
  assert.equal(describeUpdate({ kind: 'idle' }, 'notify'), 'Checks GitHub Releases automatically.');
  assert.match(describeUpdate({ kind: 'available', version: '0.3.1' }, 'automatic', now, false), /installed by its package or a new AppImage/);
  assert.match(describeUpdate({ kind: 'error', message: 'offline' }, 'automatic'), /offline$/);
});

