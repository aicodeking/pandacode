// Chromium launch, the private browser supervisor's process and pipe plumbing, and RSS budgets.
import childProcess, { execFile, spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { tmpdir } from "node:os";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { accessSync, constants as fsConstants, statSync } from "node:fs";
import { chmod, mkdtemp, readFile, rm } from "node:fs/promises";
import { join, posix, win32 } from "node:path";
import { fileURLToPath } from "node:url";
import { filterAbsolutePathEntries } from "./providers.mjs";
import { buildWindowsBrowserJobCommand, sampleWindowsBrowserJobRssBytes } from "./fs-safe.mjs";

/** The supervisor runs `node audit.mjs --browser-supervisor <workDir>`, the CLI entry point. */
const SUPERVISOR_ENTRY = fileURLToPath(new URL("./audit.mjs", import.meta.url));
export const MAX_BROWSER_RSS_BYTES = 1024 * 1024 * 1024;
export const MAX_PNG_BYTES = 16 * 1024 * 1024;
export const MAX_AUDIT_SCREENSHOT_BYTES = 64 * 1024 * 1024;
const execFileAsync = promisify(execFile);

export const browserServers = new WeakMap();
export const BROWSER_CLOSE_MS = 3000;

async function withinCloseDeadline(close, timeoutMs = BROWSER_CLOSE_MS) {
  let timeout;
  try {
    await Promise.race([
      Promise.resolve().then(close),
      new Promise((_, reject) => {
        timeout = setTimeout(() => reject(new Error("Browser cleanup timed out")), timeoutMs);
      }),
    ]);
  } finally {
    clearTimeout(timeout);
  }
}

export async function closeWithTimeout(close, timeoutMs) {
  try { await withinCloseDeadline(close, timeoutMs); return true; }
  catch { return false; }
}

export async function closeAfterFailure(browser, original) {
  try { await browser.close(); }
  catch (error) {
    if (!original || original === error) throw error;
    throw new AggregateError([original, error], `${original.message}; ${error.message}`);
  }
}

async function shutdownServer(server, graceful, timeoutMs) {
  const child = server.process();
  let onExit;
  const exited = new Promise(resolve => {
    onExit = resolve;
    if (child.exitCode != null || child.signalCode != null) resolve();
    else { child.once("exit", resolve); child.once("close", resolve); }
  });
  try {
    const closed = await closeWithTimeout(() => Promise.all([graceful(), exited]), timeoutMs);
    if (!closed) await withinCloseDeadline(() => Promise.all([server.kill(), exited]), timeoutMs);
    await server.verifyEmpty?.();
  } catch (error) {
    throw new Error(`Chromium teardown failed: ${error.message}`, { cause: error });
  } finally {
    child.off("exit", onExit);
    child.off("close", onExit);
  }
}

export function ownBrowserServer(browser, server, timeoutMs = BROWSER_CLOSE_MS) {
  browserServers.set(browser, server);
  const disconnect = browser.close.bind(browser);
  let shutdown;
  browser.close = () => shutdown ??= shutdownServer(server, () => Promise.all([disconnect(), server.close()]), timeoutMs);

  return browser;
}

export async function checkBrowserMemory(browser, maxBytes = MAX_BROWSER_RSS_BYTES, onExceeded) {
  const server = browserServers.get(browser);
  let pid = server ? server.process()?.pid : browser.process?.()?.pid;
  if (!server && !pid) {
    const session = await browser.newBrowserCDPSession();
    try {
      const { processInfo } = await session.send("SystemInfo.getProcessInfo");
      pid = processInfo.find(p => p.type === "browser")?.id;
    } finally { await session.detach(); }
  }
  if (!Number.isSafeInteger(Number(pid)) || Number(pid) <= 0)
    throw new Error("Cannot determine browser process for memory budget");
  const rss = server?.sampleRss ? await server.sampleRss() : await sampleProcessTreeRss(pid);
  if (rss > maxBytes) {
    const error = new Error("Browser memory limit exceeded");
    onExceeded?.(error);
    if (server) await closeAfterFailure(browser, error);
    else await withinCloseDeadline(() => browser.close()).catch(cause => { throw new AggregateError([error, cause], `${error.message}; ${cause.message}`); });
    throw error;
  }
  return rss;
}

const psOptions = { timeout: 3000, maxBuffer: 8 * 1024 * 1024, windowsHide: true };
export function processHelperCommand(source = process.env, platform = process.platform) {
  if (platform === "win32") {
    const systemRoot = source?.SystemRoot
      || Object.entries(source || {}).find(([key, value]) => key.toUpperCase() === "SYSTEMROOT" && value)?.[1]
      || "C:\\Windows";
    return win32.join(systemRoot, "System32", "WindowsPowerShell", "v1.0", "powershell.exe");
  }
  return "/bin/ps";
}
export function processHelperOptions(source = process.env, platform = process.platform) {
  return {
    ...psOptions,
    cwd: tmpdir(),
    env: browserEnvironment(source, platform === "win32" ? {} : { LC_ALL: "C" }, platform),
  };
}

export async function posixProcessSnapshot(command = processHelperCommand()) {
  const snapshot = execFileAsync(command, ["-axo", "pid=,ppid=,pgid=,rss="], processHelperOptions());
  const { stdout } = await snapshot;
  return stdout.trim().split(/\r?\n/).map(line => {
    const [pid, ppid, pgid, rss] = line.trim().split(/\s+/);
    return { pid: Number(pid), ppid: Number(ppid), pgid: Number(pgid), rss };
  }).filter(row => row.pid !== snapshot.child.pid);
}

/** Parse Linux `/proc/<pid>/smaps_rollup` `Pss:` (in kB) to bytes, or null if absent. */
export function parseLinuxSmapsRollupPssBytes(contents) {
  const match = /^Pss:[ \t]+(\d+)[ \t]+kB\r?$/m.exec(contents);
  if (!match) return null;
  const value = Number(match[1]);
  if (!Number.isSafeInteger(value) || value < 0)
    throw new Error("Invalid browser RSS sample");
  return value * 1024;
}

/** Parse Linux `/proc/<pid>/status` memory counters (in kB) to bytes.
 *  `/proc/<pid>/status` stays world-readable even for sandboxed `PR_SET_DUMPABLE=0` Chromium helpers. */
export function parseLinuxStatusMemoryBytes(contents) {
  const readKb = (field) => {
    const match = new RegExp(`^${field}:[ \\t]+(\\d+)[ \\t]+kB\\r?$`, "m").exec(contents);
    if (!match) return null;
    const value = Number(match[1]);
    if (!Number.isSafeInteger(value) || value < 0)
      throw new Error("Invalid browser RSS sample");
    return value * 1024;
  };
  const vmRss = readKb("VmRSS");
  if (vmRss === null) {
    // Zombies / kernel threads have no mm (no VmRSS line) and 0 resident memory.
    return { anon: 0, file: 0, shmem: 0, vmRss: 0, hasBreakdown: true };
  }
  const anon = readKb("RssAnon");
  const file = readKb("RssFile");
  const shmem = readKb("RssShmem");
  if (anon === null || file === null || shmem === null) {
    return { anon: vmRss, file: 0, shmem: 0, vmRss, hasBreakdown: false };
  }
  return { anon, file, shmem, vmRss, hasBreakdown: true };
}

/** Measure true physical RAM across a Linux process set without 5-7x double-counting
 *  read-only shared mappings (the Chrome binary, shared libraries, and pak files).
 *  Prefers exact kernel `Pss` from `/proc/<pid>/smaps_rollup`; when sandboxed helpers
 *  deny `smaps_rollup` (`EACCES` under `PR_SET_DUMPABLE=0`), falls back to world-readable
 *  `/proc/<pid>/status` (`sum(RssAnon) + sum(RssShmem) + max(RssFile)`), failing closed
 *  to `ps` RSS if `/proc` cannot be read. */
export async function sampleLinuxProcessMemoryBytes(
  rows,
  scale = 1024,
  readProcFile = (procPath) => readFile(procPath, "utf8"),
) {
  if (!rows.length) return 0;
  const smapsResults = await Promise.all(rows.map(async (row) => {
    try {
      const contents = await readProcFile(`/proc/${row.pid}/smaps_rollup`);
      const pss = parseLinuxSmapsRollupPssBytes(contents);
      if (pss !== null) return { ok: true, bytes: pss };
      if (!contents.trim()) return { ok: true, bytes: 0 };
      return { ok: false };
    } catch (error) {
      if (error?.code === "ENOENT" || error?.code === "ESRCH") return { ok: true, bytes: 0 };
      return { ok: false };
    }
  }));
  if (smapsResults.every((entry) => entry.ok)) {
    const pssTotal = smapsResults.reduce((sum, entry) => sum + entry.bytes, 0);
    if (!Number.isFinite(pssTotal) || pssTotal < 0)
      throw new Error("Invalid browser RSS sample");
    return pssTotal;
  }
  let anonSum = 0;
  let shmemSum = 0;
  let maxFile = 0;
  let fallbackSum = 0;
  const statusResults = await Promise.all(rows.map(async (row) => {
    try {
      const contents = await readProcFile(`/proc/${row.pid}/status`);
      return { kind: "status", mem: parseLinuxStatusMemoryBytes(contents) };
    } catch (error) {
      if (error?.code === "ENOENT" || error?.code === "ESRCH") return { kind: "exited" };
      return { kind: "fallback", row };
    }
  }));
  for (const entry of statusResults) {
    if (entry.kind === "exited") continue;
    if (entry.kind === "fallback") {
      fallbackSum += sumRss([entry.row], scale);
      continue;
    }
    anonSum += entry.mem.anon;
    shmemSum += entry.mem.shmem;
    if (entry.mem.file > maxFile) maxFile = entry.mem.file;
  }
  const total = anonSum + shmemSum + maxFile + fallbackSum;
  if (!Number.isFinite(total) || total < 0)
    throw new Error("Invalid browser RSS sample");
  return total;
}

async function sampleProcessTreeRss(pid) {
  if (process.platform !== "win32") {
    const rows = await posixProcessSnapshot();
    const { rss, descendants } = sampleBrowserRssBytes(rows, pid, 1024);
    if (process.platform !== "linux") return rss;
    return sampleLinuxProcessMemoryBytes(rows.filter(row => descendants.has(row.pid)), 1024);
  }
  const { stdout } = await execFileAsync(processHelperCommand(), ["-NoProfile", "-NonInteractive", "-Command",
    "Get-CimInstance Win32_Process | Select-Object ProcessId,ParentProcessId,WorkingSetSize | ConvertTo-Json -Compress"], processHelperOptions());
  const rows = [JSON.parse(stdout)].flat().map(p => ({ pid: Number(p.ProcessId), ppid: Number(p.ParentProcessId), rss: p.WorkingSetSize }));
  return sampleBrowserRssBytes(rows, pid, 1).rss;
}

export function sampleGroupRssBytes(rows, pgid) {
  const group = rows.filter(row => row.pgid === pgid);
  if (!group.some(row => row.pid === pgid)) throw new Error("Browser supervisor missing from memory snapshot");
  // The budget covers Chromium and every helper. The Node owner runs Playwright.
  return sumRss(group.filter(row => row.pid !== pgid), 1024);
}

export function sampleBrowserRssBytes(rows, pid, scale) {
  const descendants = new Set([Number(pid)]);
  let changed;
  do {
    changed = false;
    for (const row of rows) if (descendants.has(row.ppid) && !descendants.has(row.pid)) {
      descendants.add(row.pid); changed = true;
    }
  } while (changed);
  if (!rows.some(row => row.pid === Number(pid))) throw new Error("Browser process missing from memory snapshot");
  return { rss: sumRss(rows.filter(row => descendants.has(row.pid)), scale), descendants };
}

function sumRss(rows, scale) {
  let rss = 0;
  for (const row of rows) {
    const value = Number(row.rss);
    if (!/^\d+$/.test(row.rss) || !Number.isSafeInteger(value) || value < 0)
      throw new Error("Invalid browser RSS sample");
    rss += value * scale;
  }
  if (!Number.isFinite(rss) || rss < 0) throw new Error("Invalid browser RSS sample");
  return rss;
}

async function createPrivateTempDir(prefix) {
  const dir = await mkdtemp(join(tmpdir(), prefix));
  if (process.platform !== "win32") await chmod(dir, 0o700);
  return dir;
}

function isStrictWindowsAbsolutePath(candidate) {
  if (!win32.isAbsolute(candidate)) return false;
  if (!/^[A-Za-z]:[\\/]/.test(candidate) && !/^(?:\\\\|\/\/)[^\\/]+[\\/][^\\/]+/.test(candidate))
    return false;
  return !candidate.split(/[\\/]/).includes("..");
}

export function validateChromeExecutable(
  override,
  platform = process.platform,
  isFile = (filePath) => Boolean(statSync(filePath, { throwIfNoEntry: false })?.isFile()),
) {
  if (typeof override !== "string" || !override || override.includes("\0"))
    throw new Error("PANDACODE_TEST_CHROME must be a non-empty absolute path");
  const isAbsolutePath = platform === "win32"
    ? isStrictWindowsAbsolutePath(override)
    : posix.isAbsolute(override) && !override.split("/").includes("..");
  if (!isAbsolutePath)
    throw new Error(`PANDACODE_TEST_CHROME must be an absolute path: ${override}`);
  if (!isFile(override))
    throw new Error(`PANDACODE_TEST_CHROME must point to a regular executable file: ${override}`);
  if (platform !== "win32") {
    try {
      accessSync(override, fsConstants.X_OK);
    } catch {
      throw new Error(`PANDACODE_TEST_CHROME is not executable: ${override}`);
    }
  }
  return override;
}

const DEFAULT_CHROME_CANDIDATES = {
  darwin: [
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  ],
  linux: [
    "/opt/google/chrome/chrome",
    "/usr/bin/google-chrome",
    "/usr/bin/google-chrome-stable",
    "/usr/bin/chromium",
    "/usr/bin/chromium-browser",
  ],
};

function defaultChromeCandidates(platform, env = process.env) {
  if (platform === "win32") {
    const readEnv = (target) => {
      const upper = target.toUpperCase();
      for (const [key, value] of Object.entries(env || {})) {
        if (key.toUpperCase() === upper && typeof value === "string" && value) return value;
      }
      return undefined;
    };
    const roots = [
      readEnv("ProgramFiles") || "C:\\Program Files",
      readEnv("ProgramFiles(x86)") || "C:\\Program Files (x86)",
      readEnv("LOCALAPPDATA"),
    ].filter((root) => root && isStrictWindowsAbsolutePath(root));
    const seen = new Set();
    const candidates = [];
    for (const root of roots) {
      const candidate = win32.join(root, "Google", "Chrome", "Application", "chrome.exe");
      const key = candidate.toLowerCase();
      if (seen.has(key)) continue;
      seen.add(key);
      candidates.push(candidate);
    }
    return candidates;
  }
  return DEFAULT_CHROME_CANDIDATES[platform] ?? [];
}

function defaultIsExecutableFile(filePath, platform = process.platform) {
  if (!statSync(filePath, { throwIfNoEntry: false })?.isFile()) return false;
  if (platform === "win32") return true;
  try {
    accessSync(filePath, fsConstants.X_OK);
    return true;
  } catch {
    return false;
  }
}

export function resolveChromeExecutable(
  env = process.env,
  platform = process.platform,
  isExecutableFile = defaultIsExecutableFile,
) {
  if (env?.PANDACODE_TEST_CHROME) {
    return validateChromeExecutable(env.PANDACODE_TEST_CHROME, platform);
  }
  for (const candidate of defaultChromeCandidates(platform, env)) {
    if (isExecutableFile(candidate, platform)) return candidate;
  }
  throw new Error(
    `No Chrome/Chromium executable found for platform ${platform}; set PANDACODE_TEST_CHROME to a Chrome/Chromium executable`,
  );
}

export async function startChromium(cwd) {
  const executablePath = resolveChromeExecutable();
  const { chromium } = await import("@playwright/test");
  const ownedCwd = !cwd;
  const launchCwd = cwd ?? await createPrivateTempDir("pandacode-bench-chrome-");
  // Playwright detaches the browser by default and does not expose a launch cwd option.
  // Inside this single-launch supervisor only, pin Chromium's cwd to a private temp
  // directory and (on POSIX) make its one Chromium spawn inherit the pinned group.
  const originalSpawn = childProcess.spawn;
  childProcess.spawn = (command, args, options) => {
    if (command !== executablePath) return originalSpawn(command, args, options);
    const patched = { ...options, cwd: launchCwd };
    if (process.platform !== "win32") patched.detached = false;
    return originalSpawn(command, args, patched);
  };
  try {
    const browser = await chromium.launch({
      executablePath,
      chromiumSandbox: true,
      handleSIGTERM: false,
      handleSIGINT: false,
      handleSIGHUP: false,
      headless: true,
      args: [
        "--disable-gpu",
        "--disable-crashpad-for-testing",
        "--renderer-process-limit=1",
        "--disable-dev-shm-usage",
        "--js-flags=--max-old-space-size=256",
        "--host-resolver-rules=MAP * ~NOTFOUND",
        "--proxy-server=http://127.0.0.1:1",
        "--proxy-bypass-list=<-loopback>",
        "--disable-background-networking",
      ],
    });
    if (ownedCwd) {
      const close = browser.close.bind(browser);
      browser.close = async () => {
        try { await close(); }
        finally { await rm(launchCwd, { recursive: true, force: true }).catch(() => {}); }
      };
    }
    return browser;
  } catch (error) {
    if (ownedCwd) await rm(launchCwd, { recursive: true, force: true }).catch(() => {});
    throw error;
  } finally { childProcess.spawn = originalSpawn; }
}

export async function waitForEmptyGroup(pgid, excludeLeader, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  do {
    const rows = await posixProcessSnapshot();
    if (!rows.some(row => row.pgid === pgid && (!excludeLeader || row.pid !== pgid))) return true;
    if (Date.now() >= deadline) return false;
    await delay(40);
  } while (true);
}


// One bounded newline-delimited JSON frame per request or reply. Screenshots
// are written directly through the same safe writer as the in-process renderer.
export const REQUEST_LIMIT = 26 * 1024 * 1024;
export const RESPONSE_LIMIT = 16 * 1024 * 1024;
export async function* readMessages(stream, limit) {
  let chunks = [], size = 0;
  for await (const chunk of stream) {
    let start = 0;
    while (start < chunk.length) {
      const newline = chunk.indexOf(10, start);
      const end = newline < 0 ? chunk.length : newline;
      size += end - start;
      if (size > limit) throw new Error("Browser message exceeds byte limit");
      chunks.push(chunk.subarray(start, end));
      if (newline < 0) break;
      yield JSON.parse(Buffer.concat(chunks, size).toString("utf8"));
      chunks = [];
      size = 0;
      start = newline + 1;
    }
  }
  if (size) throw new Error("Truncated browser message");
}
export function sendMessage(stream, message, limit) {
  const json = JSON.stringify(message);
  if (Buffer.byteLength(json) > limit) throw new Error("Browser message exceeds byte limit");
  return new Promise((resolve, reject) => stream.write(json + "\n", error => error ? reject(error) : resolve()));
}

const BROWSER_ENV_ALLOWLIST = new Set([
  "PATH",
  "HOME",
  "TMPDIR",
  "TEMP",
  "TMP",
  "USER",
  "LOGNAME",
  "LANG",
  "LC_ALL",
  "LC_CTYPE",
  "TZ",
  "DISPLAY",
  "WAYLAND_DISPLAY",
  "XDG_RUNTIME_DIR",
  "XDG_CONFIG_HOME",
  "XDG_CACHE_HOME",
  "XAUTHORITY",
  "DBUS_SESSION_BUS_ADDRESS",
  "FONTCONFIG_FILE",
  "FONTCONFIG_PATH",
  "SYSTEMROOT",
  "COMSPEC",
  "WINDIR",
  "LOCALAPPDATA",
  "APPDATA",
  "USERPROFILE",
  "PATHEXT",
  "ProgramData",
  "SystemDrive",
  "NUMBER_OF_PROCESSORS",
  "PROCESSOR_ARCHITECTURE",
]);
const BROWSER_ENV_ALLOWLIST_UPPER = new Set([...BROWSER_ENV_ALLOWLIST].map(key => key.toUpperCase()));

/** Explicit OS/display/temp/locale allowlist for the browser supervisor and Chromium,
 *  matching native `child_env::screenshot_env` so parent provider secrets are never inherited. */
export function browserEnvironment(source = process.env, extra = {}, platform = process.platform) {
  const caseInsensitive = platform === "win32";
  const env = {};
  for (const [key, value] of Object.entries(source || {})) {
    if (value === undefined) continue;
    const allowed = caseInsensitive
      ? BROWSER_ENV_ALLOWLIST_UPPER.has(key.toUpperCase())
      : BROWSER_ENV_ALLOWLIST.has(key);
    if (allowed) env[key] = value;
  }
  for (const [key, value] of Object.entries(extra || {})) {
    if (value === undefined) continue;
    if (caseInsensitive) {
      const upper = key.toUpperCase();
      for (const existing of Object.keys(env)) {
        if (existing.toUpperCase() === upper && existing !== key) delete env[existing];
      }
    }
    env[key] = value;
  }
  for (const [key, value] of Object.entries(env)) {
    if (caseInsensitive ? key.toUpperCase() === "PATH" : key === "PATH") {
      const sanitized = filterAbsolutePathEntries(value, platform);
      // Never forward an empty PATH string; POSIX execvp treats PATH="" as CWD.
      if (sanitized) env[key] = sanitized;
      else delete env[key];
    }
  }
  return env;
}

export async function launchBrowser() {
  const posix = process.platform !== "win32";
  const executablePath = resolveChromeExecutable();
  const workDir = await createPrivateTempDir("pandacode-bench-browser-");
  let removedWorkDir;
  const cleanupWorkDir = () => removedWorkDir ??= rm(workDir, { recursive: true, force: true });
  const args = [SUPERVISOR_ENTRY, "--browser-supervisor", workDir];
  const jobName = `PandaCodeBrowser-${randomUUID()}`;
  const command = posix ? { command: process.execPath, args } :
    buildWindowsBrowserJobCommand(process.execPath, args, jobName);
  const extraEnv = {
    PANDACODE_TEST_CHROME: executablePath,
    ...command.env,
  };
  let child;
  try {
    child = spawn(command.command, command.args, { cwd: workDir, detached: posix, windowsHide: true,
      env: browserEnvironment(process.env, extraEnv), stdio: ["pipe", "pipe", "pipe"] });
  } catch (error) {
    await cleanupWorkDir().catch(() => {});
    throw error;
  }
  child.stderr.pipe(process.stderr, { end: false });
  const exited = new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("exit", (code, signal) => resolve({ code, signal }));
  });
  child.stdin.on("error", () => {}); // An exited supervisor has closed its control pipe.
  let groupEmpty = false, pending;
  const drained = (async () => {
    try {
      for await (const frame of readMessages(child.stdout, RESPONSE_LIMIT)) {
        if (frame.groupEmpty === true) groupEmpty = true;
        else pending?.resolve(frame);
      }
    } catch (error) { pending?.reject(error); }
    finally { pending?.reject(new Error("Browser supervisor exited before reply")); }
  })();
  const closePipes = () => {
    if (!child.stdin.destroyed) child.stdin.destroy();
    if (!child.stdout.destroyed) child.stdout.destroy();
    child.stderr.unpipe(process.stderr);
    if (!child.stderr.destroyed) child.stderr.destroy();
  };
  const drainAfterExit = async (graceMs = 500) => {
    const status = await exited;
    let timer;
    try {
      await Promise.race([
        drained,
        new Promise((resolve) => {
          timer = setTimeout(() => {
            if (!child.stdout.destroyed) child.stdout.destroy();
            resolve();
          }, graceMs);
          timer.unref?.();
        }),
      ]);
    } finally {
      clearTimeout(timer);
    }
    await drained;
    return status;
  };
  const owner = {
    process: () => child,
    async close() {
      if (!child.stdin.destroyed && !child.stdin.writableEnded) child.stdin.end('{"method":"close"}\n');
      const { code, signal } = await drainAfterExit();
      if (posix && !groupEmpty) throw new Error("Browser supervisor exited without confirming an empty group");
      if (code !== 0)
        throw new Error(`Browser supervisor exited with ${signal || code}`);
    },
    async kill() {
      if (!posix) {
        if (child.exitCode === null && child.signalCode === null && child.pid) child.kill();
        throw new Error("Windows Job Object teardown could not be verified");
      }
      if (child.pid) {
        try { process.kill(-child.pid, "SIGKILL"); }
        catch (error) { if (error.code !== "ESRCH") throw error; }
      }
      await this.close();
    },
    async sampleRss() {
      if (!posix) return sampleWindowsBrowserJobRssBytes(jobName);
      const rows = await posixProcessSnapshot();
      const fallback = sampleGroupRssBytes(rows, child.pid);
      if (process.platform !== "linux") return fallback;
      const helpers = rows.filter(row => row.pgid === child.pid && row.pid !== child.pid);
      return sampleLinuxProcessMemoryBytes(helpers, 1024);
    },
  };
  const timeout = 3 * BROWSER_CLOSE_MS;
  const closeWithCleanup = async () => {
    let failure;
    try { await shutdownServer(owner, () => owner.close(), timeout); }
    catch (error) { failure = error; }
    finally { closePipes(); }
    try { await cleanupWorkDir(); }
    catch (error) {
      if (failure) throw new AggregateError([failure, error], `${failure.message}; ${error.message}`);
      throw error;
    }
    if (failure) throw failure;
  };
  async function request(method, args) {
    if (pending) throw new Error("Concurrent browser request");
    try {
      const response = new Promise((resolve, reject) => { pending = { resolve, reject }; });
      const [, value] = await Promise.all([sendMessage(child.stdin, { method, args }, REQUEST_LIMIT), response]);
      if (value.error) throw Object.assign(new Error(value.error), { recoverable: !value.fatal });
      return value.response;
    } finally { pending = null; }
  }
  try {
    let info;
    await withinCloseDeadline(async () => { info = await request("version"); }, 30000);
    if (posix && info.pgid !== child.pid) throw new Error("Unexpected browser supervisor group");
    let shutdown;
    const browser = {
      version: () => info.version,
      isConnected: () => !shutdown && child.exitCode === null && child.signalCode === null,

      close: () => shutdown ??= closeWithCleanup(),
    };
    owner.renderBoard = (...args) => request("renderBoard", args);
    browserServers.set(browser, owner);
    return browser;
  } catch (error) {
    try { await closeWithCleanup(); }
    catch (teardown) { throw new AggregateError([error, teardown], `${error.message}; ${teardown.message}`); }
    throw error;
  }
}
