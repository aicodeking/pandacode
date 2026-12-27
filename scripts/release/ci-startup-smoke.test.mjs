import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { PassThrough } from 'node:stream';
import { setImmediate as settle } from 'node:timers/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { mkdir, mkdtemp, readFile, rm, writeFile, access } from 'node:fs/promises';
import { assertHostedRunner, bundleDirectory, selectPackage, smokeEnvironment, installArguments, observeProcess, linuxStartupCommand, cleanupSmokeDirectory, validatePackageSize, installedWindowsApp, smokeSidecars, smokeMacApp } from './ci-startup-smoke.mjs';

test('Linux starts Xvfb before the bus so portal services inherit the display', () => {
  assert.deepEqual(linuxStartupCommand('/tmp/build with spaces/PandaCode.AppImage'), { command: 'xvfb-run', args: ['--auto-servernum', '--server-args=-screen 0 1440x940x24', 'dbus-run-session', '--', '/tmp/build with spaces/PandaCode.AppImage'] });
});

test('startup packages obey the same 200 MiB publisher size limit', () => {
  for (const size of [1, 200 * 1024 * 1024]) assert.doesNotThrow(() => validatePackageSize(size));
  for (const size of [0, 200 * 1024 * 1024 + 1, NaN]) assert.throws(() => validatePackageSize(size), /size limit/);
});

test('busy Linux runtime cleanup never descends into a portal mount or masks the app failure', async () => {
  const directory = join(tmpdir(), 'pandacode-startup-fixture');
  const primary = new Error('updater initialization failed');
  let recursiveCalls = 0;
  const warnings = [];
  await assert.rejects(async () => {
    try { throw primary; } finally {
      await cleanupSmokeDirectory(directory, { runnerTemp: tmpdir(), platform: 'linux', removeRuntime: async path => { assert.equal(path, join(directory, 'runtime')); throw Object.assign(new Error('busy mount'), { code: 'EBUSY' }); }, removeDirectory: async () => { recursiveCalls++; }, warn: value => warnings.push(value) });
    }
  }, error => error === primary);
  assert.equal(recursiveCalls, 0);
  assert.equal(warnings.length, 1);
});

test('cleanup removes an owned empty-runtime fixture and rejects unrelated paths', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'pandacode-startup-'));
  await mkdir(join(directory, 'runtime'));
  await writeFile(join(directory, 'fixture'), 'disposable');
  await cleanupSmokeDirectory(directory, { runnerTemp: tmpdir(), platform: 'linux' });
  await assert.rejects(access(directory), { code: 'ENOENT' });
  let touched = false;
  await cleanupSmokeDirectory(join(tmpdir(), 'another-directory'), { runnerTemp: tmpdir(), removeDirectory: async () => { touched = true; }, warn: () => {} });
  assert.equal(touched, false);
});

test('file-removal errors are warnings even when the original operation succeeded', async () => {
  const warnings = [];
  await cleanupSmokeDirectory(join(tmpdir(), 'pandacode-startup-fixture'), { runnerTemp: tmpdir(), platform: 'win32', removeDirectory: async () => { throw new Error('cleanup timeout'); }, warn: value => warnings.push(value) });
  assert.equal(warnings.length, 1);
});

test('startup smoke refuses local, self-hosted, and mismatched systems', () => {
  const env = { GITHUB_ACTIONS: 'true', RUNNER_ENVIRONMENT: 'github-hosted', RUNNER_TEMP: tmpdir() };
  assert.doesNotThrow(() => assertHostedRunner(env, 'linux-x86_64', 'linux'));
  assert.doesNotThrow(() => assertHostedRunner(env, 'linux-aarch64', 'linux'));
  for (const invalid of [{}, { ...env, RUNNER_ENVIRONMENT: 'self-hosted' }, { ...env, RUNNER_TEMP: 'relative' }]) assert.throws(() => assertHostedRunner(invalid, 'linux-x86_64', 'linux'), /disposable/);
  assert.throws(() => assertHostedRunner(env, 'linux-x86_64', 'win32'), /matching/);
  assert.doesNotThrow(() => assertHostedRunner(env, 'darwin-aarch64', 'darwin'));
  assert.throws(() => assertHostedRunner(env, 'darwin-aarch64', 'linux'), /matching/);
  assert.throws(() => assertHostedRunner({}, 'darwin-aarch64', 'darwin'), /disposable/);
});

test('NSIS installs one regular app and its target-specific helper files within 100 entries', () => {
  const file = name => ({ name, isFile: () => true });
  const app = file('PandaCode.EXE'), speech = file('pandacode-speech.exe'), profiler = file('pandacode-profiler.exe');
  const extras = Array.from({ length: 98 }, (_, i) => file(`other${i}`));
  assert.equal(installedWindowsApp([app, speech, ...extras], 'windows-x86_64'), app.name);
  assert.equal(installedWindowsApp([app, speech, profiler], 'windows-aarch64'), app.name);
  assert.throws(() => installedWindowsApp([app, speech, profiler], 'windows-x86_64'), /pandacode-profiler/);
  assert.throws(() => installedWindowsApp([app, speech, file('PandaCode-Profiler.EXE')], 'windows-x86_64'), /pandacode-profiler/);
  assert.throws(() => installedWindowsApp([app, speech, profiler, ...extras], 'windows-aarch64'), /Too many/);
  assert.throws(() => installedWindowsApp([app, speech], 'windows-aarch64'), /pandacode-profiler/);
  assert.throws(() => installedWindowsApp([app], 'windows-x86_64'), /pandacode-speech/);
  assert.throws(() => installedWindowsApp([app, { ...speech, isFile: () => false }], 'windows-x86_64'), /pandacode-speech/);
  assert.throws(() => installedWindowsApp([app, file('pandacode.exe'), speech], 'windows-x86_64'), /pandacode.exe/);
  assert.throws(() => installedWindowsApp([app, speech, speech], 'windows-x86_64'), /pandacode-speech/);
});

test('engine smoke checks the packaged siblings with bounded output, EOF and a timeout', () => {
  const directory = join(tmpdir(), 'app with spaces');
  const calls = [];
  const env = { PATH: 'test-path' };
  smokeSidecars(directory, 'windows-aarch64', env, (command, args, options) => {
    calls.push(command);
    assert.deepEqual(args, []);
    assert.equal(options.cwd, directory);
    assert.equal(options.env, env);
    assert.equal(options.input, '');
    assert.equal(options.timeout, 15_000);
    assert.equal(options.maxBuffer, 64 * 1024);
    return command.endsWith('speech.exe') ? 'PCSPEECH' : 'PCPROF1';
  });
  assert.deepEqual(calls, ['pandacode-speech.exe', 'pandacode-profiler.exe'].map(name => join(directory, name)));
  assert.throws(() => smokeSidecars(directory, 'darwin-x86_64', env, () => 'wrong'), /pandacode-speech/);
  assert.throws(() => smokeSidecars(directory, 'linux-aarch64', env, () => 'PCSPEECH'), /pandacode-profiler/);
});

test('only the exact target/version package is launched', () => {
  assert.equal(selectPackage(['PandaCode_1.2.3_arm64-setup.exe'], '1.2.3', 'windows-aarch64'), 'PandaCode_1.2.3_arm64-setup.exe');
  assert.equal(selectPackage(['PandaCode_1.2.3_x64-setup.exe', 'PandaCode_1.2.3_x64-setup.exe.sig'], '1.2.3', 'windows-x86_64'), 'PandaCode_1.2.3_x64-setup.exe');
  assert.equal(selectPackage(['PandaCode_1.2.3_amd64.AppImage'], '1.2.3', 'linux-x86_64'), 'PandaCode_1.2.3_amd64.AppImage');
  assert.equal(selectPackage(['PandaCode_1.2.3_aarch64.AppImage'], '1.2.3', 'linux-aarch64'), 'PandaCode_1.2.3_aarch64.AppImage');
  assert.throws(() => selectPackage(['PandaCode_1.2.2_amd64.AppImage'], '1.2.3', 'linux-x86_64'), /exactly one/);
  assert.throws(() => selectPackage(Array(101).fill('PandaCode_1.2.3_amd64.AppImage'), '1.2.3', 'linux-x86_64'), /exactly one/);
});

test('isolated app data and literal NSIS arguments do not inherit credentials', () => {
  const directory = join(tmpdir(), 'startup with spaces');
  const env = smokeEnvironment({ HOME: '/real-user', APPDATA: '/real-data', PATH: 'path', GITHUB_TOKEN: 'secret', ANTHROPIC_API_KEY: 'secret', TAURI_SIGNING_PRIVATE_KEY: 'secret', RUST_LOG: 'info' }, directory);
  assert.equal(env.HOME, join(directory, 'home'));
  assert.equal(env.APPDATA, join(directory, 'roaming'));
  assert.equal(env.XDG_RUNTIME_DIR, join(directory, 'runtime'));
  assert.equal(env.PATH, 'path'); assert.equal(env.GDK_BACKEND, 'x11');
  assert.equal(env.GITHUB_TOKEN, undefined); assert.equal(env.ANTHROPIC_API_KEY, undefined); assert.equal(env.TAURI_SIGNING_PRIVATE_KEY, undefined);
  assert.equal(env.RUST_LOG, 'info'); assert.equal(env.PANDACODE_BOOT_TRACE, '1');
  assert.deepEqual(installArguments(directory), ['/S', `/D=${directory}`]);
  assert.throws(() => installArguments('bad"path'), /Invalid/);
});

// Fixtures that exit at once settle the observation as soon as they exit, so a long window costs
// nothing normally but keeps a cold Node start (over 1.5 s on windows-11-arm) inside it.
const EXIT_WINDOW_MS = 10_000;

test('startup observation rejects early clean exits, crashes, and missing executables', async () => {
  const options = { env: process.env, cwd: tmpdir(), durationMs: EXIT_WINDOW_MS, stdio: 'ignore' };
  await assert.rejects(observeProcess(process.execPath, ['-e', 'process.exit(0)'], options), /App exited/);
  await assert.rejects(observeProcess(process.execPath, ['-e', 'process.exit(42)'], options), /42/);
  await assert.rejects(observeProcess(join(tmpdir(), 'nonexistent-pandacode-smoke-executable'), [], options), /ENOENT/);
});

test('startup observation stops a surviving fixture and bounds installer execution', async () => {
  const options = { env: process.env, cwd: tmpdir(), durationMs: 200, stdio: 'ignore' };
  const directory = await mkdtemp(join(tmpdir(), 'pandacode-smoke-test-'));
  try {
    const pidFile = join(directory, 'pid');
    const survivor = ['-e', 'require("node:fs").writeFileSync(process.argv[1], String(process.pid)); setInterval(() => {}, 1000)', pidFile];
    // A cold Node start can outlast a short window before the pid is written; widen and retry.
    let pid;
    for (let durationMs = 1000; pid === undefined && durationMs <= 16_000; durationMs *= 2) {
      await observeProcess(process.execPath, survivor, { ...options, durationMs });
      const text = await readFile(pidFile, 'utf8').catch(error => {
        if (error.code !== 'ENOENT') throw error;
      });
      if (text) pid = Number(text);
    }
    assert.ok(Number.isInteger(pid) && pid > 0, `the survivor never wrote its pid within 16 s (read ${pid})`);
    assert.throws(() => process.kill(pid, 0), { code: 'ESRCH' }, 'the observed process must be gone before returning');
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
  await observeProcess(process.execPath, ['-e', 'process.exit(0)'], { ...options, durationMs: EXIT_WINDOW_MS, expectExit: true });
  await assert.rejects(observeProcess(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { ...options, expectExit: true }), /timeout/);
});

// What a launch prints with PANDACODE_BOOT_TRACE=1 (early_startup.rs `boot_mark`, `boot_painted`).
const RUST_MARKS = ['[boot] 1798184580205.0 rust:main +0.001ms', '[boot] 1798184580405.1 rust:built +200.100ms'];
const COMPLETE_TRACE = [...RUST_MARKS, '[boot] 1798184580805.2 js:first-render', '[boot] 1798184580821.0 js:first-frame', '[boot] 1798184580822.4 js:after-frame'];
const trace = lines => lines.map(line => `echo '${line}' >&2`).join('\n');
const observeTrace = (lines, options = {}) => observeProcess(process.execPath,
  ['-e', 'for (const line of JSON.parse(process.argv[1])) console.error(line); setInterval(() => {}, 1000)', JSON.stringify(lines)],
  { env: process.env, cwd: tmpdir(), durationMs: 100, firstFrameMs: EXIT_WINDOW_MS, ...options });

test('a complete boot trace passes', async () => {
  await observeTrace(COMPLETE_TRACE);
});

test('a trace without the page\'s first-frame mark fails', async () => {
  const missing = COMPLETE_TRACE.filter(line => !line.endsWith('js:first-frame'));
  // Neither a native mark of that name nor other output that mentions it counts.
  const lookalikes = ['[boot] 1798184580821.0 rust:first-frame +1.000ms', 'waiting for [boot] 1798184580821.0 js:first-frame'];
  await assert.rejects(observeTrace([...missing, ...lookalikes], { durationMs: 100, firstFrameMs: 2000 }), /never reported its first frame/);
});

test('an app waiting in an error dialog fails although it stays alive', async () => {
  // Startup failed before the page: only native marks, then a modal alert keeps the process up.
  await assert.rejects(observeTrace([...RUST_MARKS, 'PandaCode could not start.'], { durationMs: 100, firstFrameMs: 2000 }), /error dialog/);
});

/** An app whose output and exit the test controls, observed on a mocked clock past its minimum run time. */
async function pastMinimumRun(t) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const app = Object.assign(new EventEmitter(), { stderr: new PassThrough(), exitCode: null });
  const state = { outcome: 'waiting' };
  void observeProcess('app', [], { durationMs: 30_000, firstFrameMs: 120_000, start: () => app })
    .then(() => { state.outcome = 'passed'; }, error => { state.outcome = error.message; });
  t.mock.timers.tick(30_000);
  await settle();
  assert.equal(state.outcome, 'waiting', 'the check must keep waiting for the first frame');
  return { app, state };
}

test('a first frame after the minimum run time but within the limit passes', async t => {
  const { app, state } = await pastMinimumRun(t);
  t.mock.timers.tick(89_999);
  await settle();
  assert.equal(state.outcome, 'waiting');
  app.stderr.write(`${COMPLETE_TRACE.join('\n')}\n`);
  await settle();
  assert.equal(state.outcome, 'passed');
});

test('an exit after the minimum run time without a first frame fails as an exit', async t => {
  for (const code of [0, 42]) {
    const { app, state } = await pastMinimumRun(t);
    app.emit('exit', code, null);
    await settle();
    assert.equal(state.outcome, `App exited during the startup check (${code}).`);
    t.mock.timers.reset();
  }
});

test('no first frame by the limit fails', async t => {
  const { state } = await pastMinimumRun(t);
  t.mock.timers.tick(90_000);
  await settle();
  assert.match(state.outcome, /never reported its first frame/);
});

/** Stops an app whose group refuses the signals in `refusals`; `reapedAfter` is the signal after which its exit is seen. */
async function stopRefused(t, refusals, reapedAfter) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'] });
  const app = Object.assign(new EventEmitter(), { pid: 4242, exitCode: null, signalCode: null, stderr: new PassThrough() });
  const listeners = () => ['SIGINT', 'SIGTERM'].map(signal => process.listenerCount(signal));
  const before = listeners();
  const sent = [];
  const kill = t.mock.method(process, 'kill', (pid, signal) => {
    sent.push([pid, signal]);
    // Node learns of the exit only on a later turn, as with a real unreaped child.
    if (signal === reapedAfter) setImmediate(() => { app.signalCode = 'SIGTERM'; app.emit('exit', null, 'SIGTERM'); });
    if (refusals[signal]) throw Object.assign(new Error(`kill ${refusals[signal]}`), { code: refusals[signal] });
    return true;
  });
  let outcome;
  void observeProcess('app', [], { durationMs: 1000, platform: 'darwin', start: () => app })
    .then(() => { outcome = 'passed'; }, error => { outcome = error.message; });
  t.mock.timers.tick(1000);
  await settle();
  for (let waited = 0; outcome === undefined && waited < 10_000; waited += 250) {
    t.mock.timers.tick(250);
    await settle();
  }
  kill.mock.restore();
  t.mock.timers.reset();
  // Also when stopping the app fails: a kept pipe or listener would hold up the CI job.
  assert.ok(app.stderr.destroyed);
  assert.deepEqual(listeners(), before);
  return { outcome, sent };
}
const BOTH_SIGNALS = [[-4242, 'SIGTERM'], [-4242, 'SIGKILL']];

test('a group that refuses signals because the app already exited does not fail the check', async t => {
  assert.deepEqual(await stopRefused(t, { SIGTERM: 'EPERM', SIGKILL: 'EPERM' }, 'SIGTERM'), { outcome: 'passed', sent: BOTH_SIGNALS });
  // The exit is seen only after the last signal was refused.
  assert.deepEqual(await stopRefused(t, { SIGKILL: 'EPERM' }, 'SIGKILL'), { outcome: 'passed', sent: BOTH_SIGNALS });
  assert.deepEqual(await stopRefused(t, { SIGTERM: 'EPERM', SIGKILL: 'ESRCH' }), { outcome: 'passed', sent: BOTH_SIGNALS });
});

test('an app that refuses to be stopped and keeps running fails the check', async t => {
  assert.deepEqual(await stopRefused(t, { SIGTERM: 'EPERM', SIGKILL: 'EPERM' }), { outcome: 'kill EPERM', sent: BOTH_SIGNALS });
  // Any other error is never the exit race.
  assert.deepEqual(await stopRefused(t, { SIGTERM: 'EINVAL' }, 'SIGTERM'), { outcome: 'kill EINVAL', sent: BOTH_SIGNALS.slice(0, 1) });
});

test('only an app that must draw may show its window', async () => {
  for (const [firstFrameMs, windowsHide] of [[1000, false], [0, true]]) {
    let launched;
    const start = (_command, _args, options) => {
      launched = options;
      const app = Object.assign(new EventEmitter(), { stderr: new PassThrough(), exitCode: 0 });
      setImmediate(() => app.emit('exit', 0, null));
      return app;
    };
    await assert.rejects(observeProcess('app', [], { durationMs: EXIT_WINDOW_MS, firstFrameMs, start }), /App exited/);
    assert.equal(launched.windowsHide, windowsHide);
  }
});

// Shell scripts stand in for the signed app's executables, so these need a Unix host.
const unixOnly = { skip: process.platform === 'win32' && 'the fake app executables are shell scripts' };

async function withFakeMacApp(app, check, speech = 'printf PCSPEECH') {
  const directory = await mkdtemp(join(tmpdir(), 'pandacode smoke test '));
  try {
    const bundle = bundleDirectory('darwin-aarch64', directory);
    const executables = join(bundle, '../macos/PandaCode.app/Contents/MacOS');
    await mkdir(executables, { recursive: true });
    const log = join(directory, 'log');
    for (const [name, body] of [['pandacode-speech', speech], ['pandacode-profiler', 'printf PCPROF1'], ['pandacode', app]]) {
      await writeFile(join(executables, name), `#!/bin/sh\necho "${name} $$" >> "$SMOKE_LOG"\n${body}\n`, { mode: 0o755 });
    }
    const started = async () => (await readFile(log, 'utf8')).trim().split('\n').map(line => line.split(' '));
    const run = (durationMs, firstFrameMs = EXIT_WINDOW_MS) => smokeMacApp(bundle, 'darwin-aarch64', { ...process.env, SMOKE_LOG: log }, { cwd: directory, durationMs, firstFrameMs });
    await check({ run, started, log });
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

test('the macOS check fails when the app exits early, even cleanly', unixOnly, async () => {
  for (const code of [0, 42]) {
    await withFakeMacApp(`exit ${code}`, async ({ run, started }) => {
      await assert.rejects(run(EXIT_WINDOW_MS), new RegExp(`App exited during the startup check \\(${code}\\)`));
      assert.deepEqual((await started()).map(([name]) => name), ['pandacode-speech', 'pandacode-profiler', 'pandacode']);
    });
  }
});

test('the macOS check runs the helpers, then passes and stops an app that stays alive', unixOnly, async () => {
  await withFakeMacApp(`${trace(COMPLETE_TRACE)}\nexec sleep 600`, async ({ run, started, log }) => {
    // A busy host can outlast a short window before the app logs its pid; widen and retry.
    let runs;
    for (let durationMs = 500; runs?.length !== 3 && durationMs <= 16_000; durationMs *= 2) {
      await rm(log, { force: true });
      await run(durationMs);
      runs = await started();
    }
    assert.deepEqual(runs.map(([name]) => name), ['pandacode-speech', 'pandacode-profiler', 'pandacode']);
    assert.throws(() => process.kill(Number(runs[2][1]), 0), { code: 'ESRCH' }, 'the app must be gone before returning');
  });
});

test('the macOS check never starts the app after a bad helper greeting', unixOnly, async () => {
  await withFakeMacApp('exec sleep 600', async ({ run, started }) => {
    await assert.rejects(run(EXIT_WINDOW_MS), /pandacode-speech/);
    assert.deepEqual((await started()).map(([name]) => name), ['pandacode-speech']);
  }, 'printf wrong');
});

test('the startup check looks for the installer where the build leaves it', () => {
  assert.equal(bundleDirectory('windows-x86_64', '/repo'), join('/repo', 'src-tauri/target', 'x86_64-pc-windows-msvc', 'release/bundle', 'nsis'));
  assert.equal(bundleDirectory('linux-x86_64', '/repo'), join('/repo', 'src-tauri/target', 'x86_64-unknown-linux-gnu', 'release/bundle', 'appimage'));
});
