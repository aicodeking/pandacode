// CI startup check only: survival is not proof of rendering or feature behavior. macOS and Windows
// must also report the page's first frame, so an app waiting in an error dialog fails.
// Never launch a developer's installed app or run against a self-hosted runner.
import { execFileSync, spawn } from 'node:child_process';
import { mkdir, mkdtemp, readdir, rmdir, chmod, readFile, stat } from 'node:fs/promises';
import { basename, dirname, isAbsolute, join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { root, targetConfig, targets, isMain } from './common.mjs';
import { sidecars } from './sidecars.mjs';

export function assertHostedRunner(env, target, platform = process.platform) {
  if (env.GITHUB_ACTIONS !== 'true' || env.RUNNER_ENVIRONMENT !== 'github-hosted' || !env.RUNNER_TEMP || !isAbsolute(env.RUNNER_TEMP)) {
    throw new Error('Startup smoke is restricted to disposable GitHub-hosted runners.');
  }
  if (targetConfig(target).platform !== platform) {
    throw new Error('Startup smoke requires the matching host platform.');
  }
}

const windowsHelpers = new Set(Object.keys(targets)
  .filter(key => targets[key].platform === 'win32')
  .flatMap(key => sidecars(key).map(engine => engine.filename)));

export function installedWindowsApp(entries, target) {
  if (entries.length > 100) throw new Error('Too many NSIS installation entries.');
  const expected = ['pandacode.exe', ...sidecars(target).map(engine => engine.filename)];
  for (const entry of entries) {
    const filename = entry.name.toLowerCase();
    if (windowsHelpers.has(filename) && !expected.includes(filename)) {
      throw new Error(`NSIS must not install ${filename} on ${target}.`);
    }
  }
  for (const filename of expected) {
    const matches = entries.filter(entry => entry.name.toLowerCase() === filename);
    if (matches.length !== 1 || !matches[0].isFile()) throw new Error(`NSIS must install exactly one ${filename}.`);
  }
  return entries.find(entry => entry.name.toLowerCase() === 'pandacode.exe').name;
}

// Each engine writes its protocol greeting and exits on EOF. This exercises the
// packaged executable and its runtime dependencies without loading any models.
export function smokeSidecars(directory, target, env, execute = execFileSync) {
  for (const { name, filename } of sidecars(target)) {
    const hello = execute(join(directory, filename), [], {
      env, cwd: directory, windowsHide: true, input: '', encoding: 'utf8',
      timeout: 15_000, killSignal: 'SIGKILL', maxBuffer: 64 * 1024,
    });
    if (hello !== (name === 'pandacode-speech' ? 'PCSPEECH' : 'PCPROF1')) {
      throw new Error(`Unexpected startup greeting from ${filename}.`);
    }
  }
}

export function selectPackage(names, version, target) {
  const expected = targetConfig(target).built(version);
  if (names.length > 100 || names.filter(name => name === expected).length !== 1) {
    throw new Error(`Expected exactly one built package: ${expected}`);
  }
  return expected;
}

/** Where Tauri leaves the target's installer, from the same config the build uses. */
export function bundleDirectory(target, base = root) {
  const config = targetConfig(target);
  return join(base, 'src-tauri/target', config.triple, 'release/bundle', config.bundleDir);
}

export function smokeEnvironment(env, directory) {
  const clean = { ...env };
  for (const key of Object.keys(clean)) {
    if (/^(APPLE_|TAURI_SIGNING_)/.test(key) || /(_TOKEN|_SECRET|_PASSWORD|_API_KEY)$/.test(key)) delete clean[key];
  }
  return { ...clean, HOME: join(directory, 'home'), USERPROFILE: join(directory, 'home'), APPDATA: join(directory, 'roaming'), LOCALAPPDATA: join(directory, 'local'), XDG_CONFIG_HOME: join(directory, 'config'), XDG_DATA_HOME: join(directory, 'data'), XDG_CACHE_HOME: join(directory, 'cache'), XDG_RUNTIME_DIR: join(directory, 'runtime'), GDK_BACKEND: 'x11', APPIMAGE_EXTRACT_AND_RUN: '1', PANDACODE_BOOT_TRACE: '1' };
}

export function installArguments(directory) {
  if (/["\r\n\0]/.test(directory)) throw new Error('Invalid temporary install path.');
  // NSIS requires /D last and unquoted, including paths with spaces. This goes
  // directly to CreateProcess, never cmd.exe or PowerShell.
  return ['/S', `/D=${directory}`];
}

export function linuxStartupCommand(installer) {
  // The bus and every activated portal must inherit Xvfb's DISPLAY.
  return { command: 'xvfb-run', args: ['--auto-servernum', '--server-args=-screen 0 1440x940x24', 'dbus-run-session', '--', installer] };
}

export function validatePackageSize(size) {
  if (!Number.isSafeInteger(size) || size < 1 || size > 200 * 1024 * 1024) throw new Error('The packaged installer exceeds the release size limit (1 byte–200 MiB).');
}

function removeSmokeFiles(directory) {
  // Run removal outside this process so even blocked filesystem IO cannot keep
  // the startup check alive. Linux runtime mounts are excluded before this call.
  return new Promise((resolve, reject) => {
    const cleaner = spawn(process.execPath, ['-e', 'require("node:fs/promises").rm(process.argv[1], {recursive:true,force:true,maxRetries:2,retryDelay:100}).catch(()=>{process.exitCode=1})', directory], { shell: false, windowsHide: true, stdio: 'ignore' });
    const timer = setTimeout(() => { cleaner.kill('SIGKILL'); cleaner.unref(); reject(new Error('cleanup timeout')); }, 3000);
    cleaner.once('error', error => { clearTimeout(timer); reject(error); });
    cleaner.once('exit', code => { clearTimeout(timer); code === 0 ? resolve() : reject(new Error('temporary files are still busy')); });
  });
}

export async function cleanupSmokeDirectory(directory, { runnerTemp = process.env.RUNNER_TEMP, platform = process.platform, removeRuntime = rmdir, removeDirectory = removeSmokeFiles, warn = console.warn } = {}) {
  // Only a direct mkdtemp child owned by this check may be removed.
  if (!runnerTemp || dirname(resolve(directory)) !== resolve(runnerTemp) || !basename(directory).startsWith('pandacode-startup-')) {
    warn('Startup cleanup skipped a directory outside the owned CI temporary path.');
    return;
  }
  try {
    if (platform === 'linux') {
      try {
        // Never descend into XDG_RUNTIME_DIR: document portals can leave FUSE
        // mounts here after an app crash. Nonrecursive rmdir fails immediately.
        await removeRuntime(join(directory, 'runtime'));
      } catch (error) {
        if (error.code !== 'ENOENT') {
          warn('Startup cleanup left the occupied runtime directory for disposable runner teardown.');
          return;
        }
      }
    }
    await removeDirectory(directory);
  } catch {
    // Cleanup must neither replace an app failure nor turn a passed startup
    // check into an unrelated EBUSY failure. The hosted runner is disposable.
    warn('Startup cleanup could not remove all temporary files; runner teardown will remove them.');
  }
}

const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
/** How long Node may take to notice that a child it could not signal has exited. */
const REAP_LIMIT_MS = 2000;
const isRunning = child => child.exitCode === null && child.signalCode === null;

/**
 * Signals the child's process group; a group that is gone needs none. Returns an EPERM instead of
 * throwing it: macOS also answers EPERM when every process left in the group has exited but is not
 * reaped yet, so the caller must check whether the child is still running.
 */
function signalGroup(child, signal) {
  try { process.kill(-child.pid, signal); } catch (error) {
    if (error.code === 'EPERM') return error;
    if (error.code !== 'ESRCH') throw error;
  }
  return null;
}

async function killTree(child, platform) {
  if (!child.pid) return;
  if (platform === 'win32') {
    // The owned root process remains alive until taskkill resolves its children.
    // Resolve it under System32: PATH need not carry System32 (Git Bash strips it),
    // and a missing taskkill leaves the fixture running for the whole test run.
    const taskkill = join(process.env.SystemRoot || process.env.WINDIR || 'C:\\Windows', 'System32', 'taskkill.exe');
    await new Promise(resolve => {
      const killer = spawn(taskkill, ['/PID', String(child.pid), '/T', '/F'], { shell: false, windowsHide: true, stdio: 'ignore', timeout: 10_000 });
      killer.once('error', resolve); killer.once('close', resolve);
    });
  } else {
    // A refused SIGTERM is not judged here: SIGKILL follows and settles it.
    signalGroup(child, 'SIGTERM');
    await delay(250);
    const refused = signalGroup(child, 'SIGKILL');
    if (!refused) return;
    for (let waited = 0; isRunning(child) && waited < REAP_LIMIT_MS; waited += 250) await delay(250);
    if (isRunning(child)) throw refused;
  }
}

// boot_painted (src-tauri/src/early_startup.rs) prints the page's launch marks to stderr once the
// main window has drawn a usable frame.
const FIRST_FRAME = /^\[boot\] \d+(?:\.\d+)? js:first-frame\r?$/;
/** How long a slow runner may take to draw; the launch time itself is printed, never judged. */
const FIRST_FRAME_LIMIT_MS = 120_000;

/** With `firstFrameMs`, the app must also report its first frame within that many ms of starting. */
export async function observeProcess(command, args, { env, cwd, durationMs, firstFrameMs = 0, expectExit = false, platform = process.platform, windowsVerbatimArguments = false, stdio = 'inherit', start = spawn }) {
  const started = Date.now();
  // On Windows, windowsHide starts the process with SW_HIDE, which overrides the app's first
  // ShowWindow call; an app that must draw has to be allowed to show its window.
  const child = start(command, args, { env, cwd, shell: false, detached: platform !== 'win32', windowsHide: !firstFrameMs, windowsVerbatimArguments, stdio: firstFrameMs ? ['ignore', 'inherit', 'pipe'] : stdio });
  const timers = [];
  const wait = ms => new Promise(resolve => { timers.push(setTimeout(() => resolve(null), ms)); });
  const ended = new Promise(resolve => {
    child.once('error', error => resolve({ error }));
    child.once('exit', (code, signal) => resolve({ code, signal }));
  });
  let drawn = false;
  const frame = firstFrameMs && new Promise(resolve => {
    createInterface({ input: child.stderr }).on('line', line => {
      console.error(line);
      if (drawn || !FIRST_FRAME.test(line)) return;
      drawn = true;
      console.log(`First frame reported ${Date.now() - started} ms after starting the app.`);
      resolve(null);
    });
  });
  const interrupted = () => { void killTree(child, platform); };
  process.once('SIGINT', interrupted); process.once('SIGTERM', interrupted);
  try {
    let result = await Promise.race([ended, wait(durationMs)]);
    if (!result && firstFrameMs && !drawn) result = await Promise.race([ended, frame, wait(started + firstFrameMs - Date.now())]);
    if (result?.error) throw result.error;
    if (expectExit) {
      if (!result) throw new Error('Installer did not finish within the startup-smoke timeout.');
      if (result.code !== 0) throw new Error(`Installer failed (${result.code ?? result.signal}).`);
    } else if (result) {
      throw new Error(`App exited during the startup check (${result.code ?? result.signal}).`);
    } else if (firstFrameMs && !drawn) {
      throw new Error('The app stayed alive but never reported its first frame; it may be waiting in an error dialog.');
    }
  } finally {
    timers.forEach(clearTimeout);
    // Completed installers need no termination; startup processes are always stopped.
    try {
      if (!expectExit || child.exitCode === null) await killTree(child, platform);
    } finally {
      // A surviving process may still hold the pipe, which would keep this one alive.
      child.stderr?.destroy();
      process.removeListener('SIGINT', interrupted); process.removeListener('SIGTERM', interrupted);
    }
  }
}

/** Runs the signed app's helpers, then the app itself, from the .app beside the DMG directory. */
export async function smokeMacApp(bundle, target, env, { cwd, durationMs = 30_000, firstFrameMs = FIRST_FRAME_LIMIT_MS }) {
  // build.mjs already compared both downloads to this signed app.
  const executables = join(dirname(bundle), 'macos/PandaCode.app/Contents/MacOS');
  smokeSidecars(executables, target, env);
  // Not through `open`: the app must be our child, with this environment, to see it exit.
  await observeProcess(join(executables, 'pandacode'), [], { env, cwd, durationMs, firstFrameMs });
}

async function main() {
  const target = process.env.RELEASE_TARGET;
  assertHostedRunner(process.env, target);
  const { version } = JSON.parse(await readFile(join(root, 'src-tauri/tauri.conf.json'), 'utf8'));
  const bundle = bundleDirectory(target);
  const directory = await mkdtemp(join(process.env.RUNNER_TEMP, 'pandacode-startup-'));
  const env = smokeEnvironment(process.env, directory);
  try {
    for (const name of ['home', 'roaming', 'local', 'config', 'data', 'cache', 'runtime']) await mkdir(join(directory, name), { mode: 0o700 });
    if (target.startsWith('darwin-')) {
      await smokeMacApp(bundle, target, env, { cwd: directory });
      console.log(`${target}: signed app helpers returned their protocol greetings and the app stayed alive and drew its first frame (no other GUI or agent behavior asserted).`);
      return;
    }
    const installer = join(bundle, selectPackage(await readdir(bundle), version, target));
    const size = (await stat(installer)).size;
    console.log(`Packaged installer: ${size} bytes (${(size / 1024 / 1024).toFixed(1)} MiB; release limit 200 MiB).`);
    validatePackageSize(size);
    if (target.startsWith('linux-')) {
      await chmod(installer, 0o755);
      const { APPIMAGE_EXTRACT_AND_RUN, ...extractEnv } = env;
      await observeProcess(installer, ['--appimage-extract', 'usr/bin/*'], {
        env: extractEnv, cwd: directory, durationMs: 30_000, expectExit: true, stdio: 'ignore',
      });
      smokeSidecars(join(directory, 'squashfs-root/usr/bin'), target, env);
      const { command, args } = linuxStartupCommand(installer);
      await observeProcess(command, args, { env, cwd: directory, durationMs: 15_000 });
    } else {
      const destination = join(directory, 'installed');
      // WebView2 bootstrap may download its runtime on a clean runner.
      await observeProcess(installer, installArguments(destination), { env, cwd: directory, durationMs: 120_000, expectExit: true, windowsVerbatimArguments: true });
      const app = installedWindowsApp(await readdir(destination, { withFileTypes: true }), target);
      smokeSidecars(destination, target, env);
      await observeProcess(join(destination, app), [], { env, cwd: directory, durationMs: 30_000, firstFrameMs: FIRST_FRAME_LIMIT_MS });
    }
    console.log(`${target}: packaged helpers returned their protocol greetings and the app stayed alive${target.startsWith('windows-') ? ' and drew its first frame' : ''} (no other GUI or agent behavior asserted).`);
  } finally {
    await cleanupSmokeDirectory(directory);
  }
}

if (isMain(import.meta.url)) {
  main().catch(error => { console.error(error.message); process.exitCode = 1; });
}
