import { spawn } from "node:child_process";
import { accessSync, chmodSync, constants as fsConstants, mkdtempSync, rmSync, statSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, posix, resolve, win32 } from "node:path";
import { readBoundedFile, writeSafeFile, assertDisjointPaths, buildWindowsPowerShellCommand } from "./fs-safe.mjs";

const POST_EXIT_CLOSE_MS = 2000;
const CLARIFICATION_TOPICS = ["audience", "platform", "visual", "workflow"];
const MAX_CLARIFICATION_QUESTIONS = 4;
const MAX_CLARIFICATION_QUESTION_LENGTH = 500;

const DEFAULT_COMMANDS = {
  antigravity: "agy",
};
export const NATIVE_SANDBOXED_PROVIDERS = new Set(["mock"]);
export function requireProviderSandbox(provider, allowUnsandboxed = false) {
  if (!NATIVE_SANDBOXED_PROVIDERS.has(provider) && !allowUnsandboxed)
    throw new Error(`Provider "${provider}" requires explicit live-provider opt-in; run inside a disposable container/VM and pass --allow-unsandboxed-provider (or allowUnsandboxed: true), or use --provider mock.`);
}
function agySettings(cwd) {
  return JSON.stringify({ permissions: {
    allow: ["read_file", "write_file", "edit_file"].map(tool => `${tool}(${resolve(cwd)}/**)`),
    deny: ["run_command(*)"],
  } });
}
const WINDOWS_JOB_SCRIPT = String.raw`
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class BenchJob {
    const uint JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE = 0x2000, CREATE_SUSPENDED = 4;
    const uint EXTENDED_STARTUPINFO_PRESENT = 0x80000, STARTF_USESTDHANDLES = 0x100;
    const int JobObjectExtendedLimitInformation = 9, PROC_THREAD_ATTRIBUTE_JOB_LIST = 0x2000D;
    const int PROC_THREAD_ATTRIBUTE_HANDLE_LIST = 0x20002;

    [StructLayout(LayoutKind.Sequential)]
    struct BasicLimits {
        public long ProcessTime, JobTime;
        public uint Flags;
        public UIntPtr MinWorkingSet, MaxWorkingSet;
        public uint ActiveProcesses;
        public UIntPtr Affinity;
        public uint Priority, SchedulingClass;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct ExtendedLimits {
        public BasicLimits Basic;
        public ulong ReadOps, WriteOps, OtherOps, ReadBytes, WriteBytes, OtherBytes;
        public UIntPtr ProcessMemory, JobMemory, PeakProcessMemory, PeakJobMemory;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct StartupInfo {
        public int Size;
        public IntPtr Reserved, Desktop, Title;
        public uint X, Y, Width, Height, CharsX, CharsY, Fill, Flags;
        public ushort ShowWindow, ReservedBytes;
        public IntPtr ReservedData, Input, Output, Error;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct StartupInfoEx {
        public StartupInfo Info;
        public IntPtr Attributes;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct ProcessInfo {
        public IntPtr Process, Thread;
        public uint ProcessId, ThreadId;
    }

    [DllImport("kernel32.dll", SetLastError=true)] static extern IntPtr CreateJobObjectW(IntPtr security, IntPtr name);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool SetInformationJobObject(IntPtr job, int kind, ref ExtendedLimits limits, int size);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool InitializeProcThreadAttributeList(IntPtr list, int count, int flags, ref IntPtr size);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool UpdateProcThreadAttribute(IntPtr list, int flags, IntPtr kind, IntPtr value, IntPtr size, IntPtr previous, IntPtr returned);
    [DllImport("kernel32.dll")] static extern void DeleteProcThreadAttributeList(IntPtr list);
    [DllImport("kernel32.dll", CharSet=CharSet.Unicode, ExactSpelling=true, SetLastError=true)]
    static extern bool CreateProcessW(string app, StringBuilder line, IntPtr processAttributes, IntPtr threadAttributes,
        bool inherit, uint flags, IntPtr environment, IntPtr cwd, ref StartupInfoEx startup, out ProcessInfo process);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool IsProcessInJob(IntPtr process, IntPtr job, out bool member);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool SetHandleInformation(IntPtr handle, uint mask, uint flags);
    [DllImport("kernel32.dll")] static extern IntPtr GetStdHandle(int number);
    [DllImport("kernel32.dll", SetLastError=true)] static extern uint ResumeThread(IntPtr thread);
    [DllImport("kernel32.dll", SetLastError=true)] static extern uint WaitForSingleObject(IntPtr handle, uint timeout);
    [DllImport("kernel32.dll", SetLastError=true)] static extern bool GetExitCodeProcess(IntPtr process, out int code);
    [DllImport("kernel32.dll")] static extern bool TerminateProcess(IntPtr process, uint code);
    [DllImport("kernel32.dll")] static extern bool TerminateJobObject(IntPtr job, uint code);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);

    static void Check(bool success) {
        if (!success) throw new Win32Exception(Marshal.GetLastWin32Error());
    }

    // Escape for Windows native argv parsing. PowerShell never evaluates the arguments.
    static string Quote(string arg) {
        var output = new StringBuilder().Append('"');
        int slashes = 0;
        foreach (char c in arg) {
            if (c == '\\') { slashes++; continue; }
            output.Append('\\', c == '"' ? 2 * slashes + 1 : slashes).Append(c);
            slashes = 0;
        }
        return output.Append('\\', 2 * slashes).Append('"').ToString();
    }

    static IntPtr InheritedHandle(int number) {
        IntPtr handle = GetStdHandle(number);
        Check(SetHandleInformation(handle, 1, 1));
        return handle;
    }

    public static int Run(string[] argv) {
        IntPtr job = CreateJobObjectW(IntPtr.Zero, IntPtr.Zero);
        Check(job != IntPtr.Zero);
        var process = new ProcessInfo();
        var startup = new StartupInfoEx();
        IntPtr size = IntPtr.Zero, jobValue = IntPtr.Zero, handles = IntPtr.Zero;
        bool initialized = false, assigned = false;
        try {
            var limits = new ExtendedLimits();
            limits.Basic.Flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            Check(SetInformationJobObject(job, JobObjectExtendedLimitInformation, ref limits, Marshal.SizeOf(limits)));
            InitializeProcThreadAttributeList(IntPtr.Zero, 2, 0, ref size);
            startup.Attributes = Marshal.AllocHGlobal(size);
            Check(InitializeProcThreadAttributeList(startup.Attributes, 2, 0, ref size));
            initialized = true;
            jobValue = Marshal.AllocHGlobal(IntPtr.Size);
            Marshal.WriteIntPtr(jobValue, job);
            // Creation-time membership closes the gap if the wrapper is killed before ResumeThread.
            Check(UpdateProcThreadAttribute(startup.Attributes, 0, (IntPtr)PROC_THREAD_ATTRIBUTE_JOB_LIST,
                jobValue, (IntPtr)IntPtr.Size, IntPtr.Zero, IntPtr.Zero));
            startup.Info.Size = Marshal.SizeOf(startup);
            startup.Info.Flags = STARTF_USESTDHANDLES;
            startup.Info.Input = InheritedHandle(-10);
            startup.Info.Output = InheritedHandle(-11);
            startup.Info.Error = InheritedHandle(-12);
            handles = Marshal.AllocHGlobal(3 * IntPtr.Size);
            Marshal.WriteIntPtr(handles, 0, startup.Info.Input);
            Marshal.WriteIntPtr(handles, IntPtr.Size, startup.Info.Output);
            Marshal.WriteIntPtr(handles, 2 * IntPtr.Size, startup.Info.Error);
            Check(UpdateProcThreadAttribute(startup.Attributes, 0, (IntPtr)PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                handles, (IntPtr)(3 * IntPtr.Size), IntPtr.Zero, IntPtr.Zero));
            var line = new StringBuilder(string.Join(" ", Array.ConvertAll(argv, Quote)));
            Check(CreateProcessW(argv[0], line, IntPtr.Zero, IntPtr.Zero, true,
                CREATE_SUSPENDED | EXTENDED_STARTUPINFO_PRESENT, IntPtr.Zero, IntPtr.Zero, ref startup, out process));
            Check(IsProcessInJob(process.Process, job, out assigned));
            if (!assigned) {
                Check(AssignProcessToJobObject(job, process.Process));
                assigned = true;
            }
            Check(ResumeThread(process.Thread) != uint.MaxValue);
            Check(WaitForSingleObject(process.Process, uint.MaxValue) == 0);
            int code;
            Check(GetExitCodeProcess(process.Process, out code));
            return code;
        } finally {
            TerminateJobObject(job, 1);
            CloseHandle(job);
            if (process.Process != IntPtr.Zero) {
                if (!assigned) TerminateProcess(process.Process, 1);
                CloseHandle(process.Process);
            }
            if (process.Thread != IntPtr.Zero) CloseHandle(process.Thread);
            if (initialized) DeleteProcThreadAttributeList(startup.Attributes);
            Marshal.FreeHGlobal(startup.Attributes);
            Marshal.FreeHGlobal(jobValue);
            Marshal.FreeHGlobal(handles);
        }
    }
}
'@
$argv = ConvertFrom-Json -InputObject ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($env:PANDACODE_BENCH_JOB_INPUT)))
Remove-Item Env:PANDACODE_BENCH_JOB_INPUT
exit ([BenchJob]::Run([string[]]$argv))
`;

export function buildWindowsJobCommand(command, args) {
  if ([command, ...args].some(arg => arg.includes("\0"))) throw new Error("NUL in provider command");
  return buildWindowsPowerShellCommand(WINDOWS_JOB_SCRIPT, {
    PANDACODE_BENCH_JOB_INPUT: Buffer.from(JSON.stringify([command, ...args])).toString("base64"),
  });
}

const DEFAULT_WINDOWS_PATHEXT = ".COM;.EXE;.BAT;.CMD";

function isWindowsAbsolutePath(candidate) {
  return (
    win32.isAbsolute(candidate) &&
    (/^[A-Za-z]:[\\/]/.test(candidate) || /^(?:\\\\|\/\/)[^\\/]+[\\/][^\\/]+/.test(candidate))
  );
}

/** Keep only non-empty absolute directory entries in PATH so CWD (`.`, empty `::`, or relative paths) is never searched. */
export function filterAbsolutePathEntries(pathValue, platform = process.platform) {
  if (typeof pathValue !== "string" || !pathValue) return "";
  const pathApi = platform === "win32" ? win32 : posix;
  return pathValue
    .split(pathApi.delimiter)
    .filter((entry) => {
      const candidate = platform === "win32" ? entry.replace(/^"|"$/g, "") : entry;
      return candidate.length > 0 && (platform === "win32" ? isWindowsAbsolutePath(candidate) : pathApi.isAbsolute(candidate));
    })
    .join(pathApi.delimiter);
}

function getEnvCaseInsensitive(env, name) {
  if (!env) return undefined;
  const upper = name.toUpperCase();
  for (const [key, value] of Object.entries(env)) {
    if (key.toUpperCase() === upper && value !== undefined) return value;
  }
  return undefined;
}

function parseWindowsPathExt(pathExt) {
  const raw = typeof pathExt === "string" && pathExt.trim() ? pathExt : DEFAULT_WINDOWS_PATHEXT;
  const seen = new Set();
  const extensions = [];
  for (const part of raw.split(";")) {
    const ext = part.trim();
    if (!ext.startsWith(".") || ext.length < 2 || /[\\/:*?"<>|\0]/.test(ext)) continue;
    const upper = ext.toUpperCase();
    if (seen.has(upper)) continue;
    seen.add(upper);
    extensions.push(ext);
  }
  return extensions.length ? extensions : DEFAULT_WINDOWS_PATHEXT.split(";");
}

function windowsExecutableCandidates(base, extensions) {
  const ext = win32.extname(base).toLowerCase();
  const candidates = [];
  const seen = new Set();
  const add = (value) => {
    if (!seen.has(value)) {
      seen.add(value);
      candidates.push(value);
    }
  };
  if (ext) add(base);
  if (!ext || !extensions.some((allowed) => allowed.toLowerCase() === ext)) {
    for (const suffix of extensions) {
      add(`${base}${suffix}`);
      const lower = suffix.toLowerCase();
      if (lower !== suffix) add(`${base}${lower}`);
    }
  }
  return candidates;
}

function isWindowsExecutableFile(filePath) {
  return Boolean(statSync(filePath, { throwIfNoEntry: false })?.isFile());
}

export function resolveWindowsProviderExecutable(
  command,
  searchPath = "",
  pathExt = DEFAULT_WINDOWS_PATHEXT,
  isFile = isWindowsExecutableFile,
) {
  if (typeof command !== "string" || !command || command.includes("\0"))
    throw Object.assign(new Error(`Invalid provider executable: ${command}`), { code: "ENOENT" });
  const extensions = parseWindowsPathExt(pathExt);
  if (isWindowsAbsolutePath(command)) {
    const application = windowsExecutableCandidates(command, extensions).find((candidate) => isFile(candidate));
    if (!application)
      throw Object.assign(new Error(`Provider executable not found: ${command}`), { code: "ENOENT" });
    return application;
  }
  if (/[\\/:]/.test(command) || command === "." || command === "..")
    throw new Error(`Provider executable must be a bare name or absolute path: ${command}`);
  const sanitizedPath = filterAbsolutePathEntries(searchPath, "win32");
  const dirs = sanitizedPath
    ? sanitizedPath.split(win32.delimiter).map((dir) => dir.replace(/^"|"$/g, ""))
    : [];
  for (const dir of dirs) {
    const application = windowsExecutableCandidates(win32.join(dir, command), extensions)
      .find((candidate) => isFile(candidate));
    if (application) return application;
  }
  throw Object.assign(new Error(`Provider executable not found: ${command}`), { code: "ENOENT" });
}

function isPosixExecutableFile(filePath) {
  if (!statSync(filePath, { throwIfNoEntry: false })?.isFile()) return false;
  try {
    accessSync(filePath, fsConstants.X_OK);
    return true;
  } catch {
    return false;
  }
}

export function resolvePosixProviderExecutable(command, pathValue = process.env.PATH) {
  if (typeof command !== "string" || !command || command.includes("\0"))
    throw Object.assign(new Error(`Invalid provider executable: ${command}`), { code: "ENOENT" });
  if (posix.isAbsolute(command)) {
    if (!isPosixExecutableFile(command))
      throw Object.assign(new Error(`Provider executable not found or not executable: ${command}`), { code: "ENOENT" });
    return command;
  }
  if (command.includes("/") || command === "." || command === "..")
    throw new Error(`Provider executable must be a bare name or absolute path: ${command}`);
  const sanitizedPath = filterAbsolutePathEntries(pathValue, "linux");
  const dirs = sanitizedPath ? sanitizedPath.split(posix.delimiter) : [];
  const application = dirs.map((dir) => posix.join(dir, command)).find(isPosixExecutableFile);
  if (!application)
    throw Object.assign(new Error(`Provider executable not found: ${command}`), { code: "ENOENT" });
  return application;
}

// The detached supervisor owns its group until its final signal kills the group.
const POSIX_SUPERVISOR = `
  const { spawn } = require("node:child_process");
  const { isAbsolute } = require("node:path");
  let stopping = false;
  function teardown() {
    if (stopping) return;
    stopping = true;
    process.kill(0, "SIGTERM");
    setTimeout(() => process.kill(0, "SIGKILL"), 100);
  }
  process.on("SIGTERM", teardown);
  process.on("disconnect", teardown);
  function report(status) {
    if (process.connected) process.send(status, error => { if (error) teardown(); });
  }
  const [command, ...args] = process.argv.slice(1);
  if (!isAbsolute(command)) {
    report({ error: "Provider executable must be an absolute path" });
    teardown();
  } else {
    const cli = spawn(command, args, { stdio: "inherit" });
    cli.once("error", error => report({ error: error.message }));
    cli.once("exit", (code, signal) => report({ code, signal }));
  }
`;

function spawnInProviderGroup(spawnFn, command, args, options) {
  if (process.platform !== "win32") {
    const searchPath = options.env ? options.env.PATH : process.env.PATH;
    const application = resolvePosixProviderExecutable(command, searchPath);
    return spawnFn(process.execPath,
      ["--input-type=commonjs", "-e", POSIX_SUPERVISOR, "--", application, ...args],
      { ...options, detached: true, stdio: [...options.stdio, "ipc"] });
  }
  // Resolve the native executable before entering the provider's workspace.
  const sourceEnv = options.env ?? {};
  const searchPath = getEnvCaseInsensitive(sourceEnv, "PATH");
  const pathExt = getEnvCaseInsensitive(sourceEnv, "PATHEXT");
  const application = resolveWindowsProviderExecutable(command, searchPath, pathExt);
  const wrapper = buildWindowsJobCommand(application, args);
  const env = { ...options.env, ...wrapper.env };
  return spawnFn(wrapper.command, wrapper.args, {
    ...options, windowsHide: true, env,
  });
}

function providerCommand(provider) {
  return (
    process.env[`PANDACODE_BENCH_${provider.toUpperCase()}`] ||
    DEFAULT_COMMANDS[provider] ||
    provider
  );
}

// Keep unrelated service credentials, agent state and executable injection vars out.
const PROVIDER_ENV = {
  codex: ["OPENAI_API_KEY", "OPENAI_BASE_URL", "OPENAI_ORG_ID", "OPENAI_PROJECT_ID", "CODEX_HOME"],
  claude: ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL", "CLAUDE_CONFIG_DIR"],
  kimi: ["KIMI_API_KEY", "KIMI_BASE_URL", "KIMI_CONFIG_FILE", "KIMI_SHARE_DIR"],
  antigravity: ["AGY_API_KEY", "AGY_CONFIG_DIR", "ANTIGRAVITY_API_KEY", "ANTIGRAVITY_CONFIG_DIR", "GOOGLE_API_KEY", "GEMINI_API_KEY", "GOOGLE_APPLICATION_CREDENTIALS"],
  opencode: ["OPENCODE_CONFIG", "OPENCODE_CONFIG_DIR", "OPENCODE_AUTH_JSON", "OPENAI_API_KEY", "OPENAI_BASE_URL", "ANTHROPIC_API_KEY", "ANTHROPIC_BASE_URL", "GOOGLE_API_KEY", "GEMINI_API_KEY"],
};
const WINDOWS_PROVIDER_ENV = [
  "SYSTEMROOT",
  "COMSPEC",
  "USERPROFILE",
  "APPDATA",
  "LOCALAPPDATA",
  "TEMP",
  "TMP",
  "PATHEXT",
  "WINDIR",
  "PROGRAMDATA",
  "PROGRAMFILES",
  "PROGRAMFILES(X86)",
  "COMMONPROGRAMFILES",
];
export function providerEnvironment(provider, source = process.env, platform = process.platform) {
  const caseInsensitive = platform === "win32";
  const allowed = new Set([
    "PATH", "HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG", "LC_ALL", "TERM",
    ...(caseInsensitive ? WINDOWS_PROVIDER_ENV : []),
    ...(PROVIDER_ENV[provider] || []),
  ]);
  const env = {};
  for (const [key, value] of Object.entries(source || {})) {
    if (value === undefined) continue;
    const normalizedKey = caseInsensitive ? key.toUpperCase() : key;
    const isPath = normalizedKey === "PATH";
    if (!isPath && !allowed.has(normalizedKey) && !/^XDG_[A-Z0-9_]+$/.test(normalizedKey)) continue;
    if (isPath) {
      const sanitized = filterAbsolutePathEntries(value, platform);
      // Never forward an empty PATH string; POSIX execvp treats PATH="" as CWD.
      if (sanitized) env[key] = sanitized;
    } else {
      env[key] = value;
    }
  }
  return env;
}

// Provider exit, timeout and the pipe deadline all join the same supervisor teardown.
function collectProvider(child, input, timeoutMs, cap, keepPrefix = false) {
  return new Promise((resolve, reject) => {
    const supervised = Boolean(child.channel);
    let status, failure, cleanup, deadline, timedOut = false, processExited = false, streamsEnded = 0;
    let exited;
    const exit = new Promise(done => { exited = done; });
    const output = keepPrefix ? [Buffer.alloc(0), Buffer.alloc(0)] : ["", ""];
    for (const [index, stream] of [child.stdout, child.stderr].entries()) {
      if (!keepPrefix) stream.setEncoding("utf8");
      stream.on("data", chunk => {
        if (keepPrefix) {
          if (output[index].length < cap)
            output[index] = Buffer.concat([output[index], chunk.subarray(0, cap - output[index].length)]);
        } else {
          output[index] = (output[index] + chunk).slice(-cap);
        }
      });
    }
    const stop = () => cleanup ??= (async () => {
      if (supervised && child.connected) child.disconnect();
      else if (process.platform === "win32" && child.pid && child.exitCode == null && child.signalCode == null) child.kill();
      if (child.pid) await exit;
    })();
    const finish = async () => {
      try {
        await stop();
        if (failure) throw failure;
        resolve({ ...status, timedOut, stdout: output[0].toString(), stderr: output[1].toString() });
      } catch (error) { reject(error); }
    };
    const begin = () => {
      clearTimeout(timer);
      deadline ??= setTimeout(() => {
        child.stdin?.destroy();
        child.stdout.destroy();
        child.stderr.destroy();
        void finish();
      }, POST_EXIT_CLOSE_MS);
      stop().catch(reject);
    };
    const finishIfDrained = () => {
      if (processExited && streamsEnded === 2) {
        clearTimeout(deadline);
        void finish();
      }
    };
    for (const stream of [child.stdout, child.stderr]) stream.once("end", () => { streamsEnded++; finishIfDrained(); });
    const timer = setTimeout(() => { timedOut = true; begin(); }, timeoutMs);
    child.once("message", message => {
      status = message;
      if (message.error) failure = new Error(message.error);
      begin();
    });
    child.once("exit", (code, signal) => {
      processExited = true;
      exited();
      status ??= { code, signal };
      begin();
      finishIfDrained();
    });
    child.once("error", error => { failure = error; exited(); begin(); });
    child.once("close", (code, signal) => {
      clearTimeout(timer);
      clearTimeout(deadline);
      status ??= { code, signal };
      exited();
      void finish();
    });
    child.stdin?.on("error", () => {});
    child.stdin?.end(input);
  });
}

/** No shell interpolation. Each invocation runs in its isolated task workspace.
 * Provider credentials/configuration are supplied by the user's installed CLI. */
export async function invokeProvider({
  provider,
  cwd,
  prompt,
  phase,
  logDir,
  outputRoot = logDir,
  model,
  timeoutMs = 300_000,
  images = [],
  allowUnsandboxed = false,
}, spawnProvider = spawn) {
  requireProviderSandbox(provider, allowUnsandboxed);
  if (typeof phase !== "string" || !/^[a-z0-9-]+$/i.test(phase)) throw new Error("Unsafe provider phase slug");
  await assertDisjointPaths(cwd, logDir);
  const promptFile = join(logDir, `${phase}-prompt.md`);
  await writeSafeFile(promptFile, prompt, outputRoot);
  let command = providerCommand(provider),
    args;
  if (provider === "codex")
    args = [
      "exec",
      "--skip-git-repo-check",
      "--ephemeral",
      "-c", 'sandbox_mode="workspace-write"',
      "-c", "sandbox_workspace_write.network_access=false",
      "-c", 'approval_policy="never"',
      ...(model ? ["--model", model] : []),
      ...images.flatMap((p) => ["--image", p]),
      "-",
    ];
  else if (provider === "claude")
    args = [
      "-p",
      "--permission-mode",
      "acceptEdits",
      "--allowedTools",
      "Read,Write,Edit,Glob,Grep",
      ...(model ? ["--model", model] : []),
    ];
  else if (provider === "kimi")
    args = [
      ...(model ? ["--model", model] : []),
      "-p",
      `Read ${promptFile} and follow its complete instructions. Work only inside ${cwd}.`,
    ];
  else if (provider === "antigravity")
    args = [
      "--disable-slash-commands",
      "--settings",
      agySettings(cwd),
      ...(model ? ["--model", model] : []),
      "--print",
      prompt,
    ];
  else if (provider === "opencode")
    args = [
      "run",
      "--auto",
      "--archived",
      ...(model ? ["--model", model] : []),
      ...images.flatMap((p) => ["--file", p]),
      prompt,
    ];
  else throw new Error(`Unsupported provider: ${provider}`);
  const runOnce = () => collectProvider(spawnInProviderGroup(spawnProvider, command, args, {
    cwd, stdio: ["pipe", "pipe", "pipe"], env: providerEnvironment(provider),
  }), ["kimi", "antigravity", "opencode"].includes(provider) ? "" : prompt, timeoutMs, 16 * 1024 * 1024);
  const started = performance.now();
  let result = await runOnce();
  for (
    let attempt = 0;
    attempt < 2 &&
    provider === "antigravity" &&
    result.code !== 0 &&
    !result.timedOut &&
    /empty conversation id/i.test(result.stderr);
    attempt++
  ) {
    await new Promise((r) => setTimeout(r, 2000 * (attempt + 1)));
    result = await runOnce();
  }
  await writeSafeFile(join(logDir, `${phase}-stdout.txt`), result.stdout, outputRoot);
  await writeSafeFile(join(logDir, `${phase}-stderr.txt`), result.stderr, outputRoot);
  const metadata = {
    command,
    args: args.map((a) => (a === prompt ? "[prompt]" : a)),
    exitCode: result.code,
    timedOut: result.timedOut,
    wallClockMs: Math.round(performance.now() - started),
    images,
  };
  await writeSafeFile(
    join(logDir, `${phase}-invocation.json`),
    JSON.stringify(metadata, null, 2),
    outputRoot,
  );
  if (result.code !== 0 || result.timedOut)
    throw new Error(
      `${provider} ${phase} ${result.timedOut ? "timed out" : `exited ${result.code}`}; inspect ${logDir}`,
    );
  return { ...metadata, stdout: result.stdout };
}
const MAX_VERSION_BYTES = 8192;

export async function providerVersion(provider, spawnVersion = spawn) {
  if (provider === "mock") return { providerVersion: "deterministic-reference-v1", providerVersionError: null };
  let probeCwd;
  try {
    probeCwd = mkdtempSync(join(tmpdir(), "design-bench-ver-"));
    if (process.platform !== "win32") chmodSync(probeCwd, 0o700);
    const child = spawnInProviderGroup(spawnVersion, providerCommand(provider), ["--version"], {
      cwd: probeCwd, stdio: ["pipe", "pipe", "pipe"], env: providerEnvironment(provider),
    });
    const { code, signal, timedOut, stdout, stderr } = await collectProvider(child, "", 5000, MAX_VERSION_BYTES, true);
    const version = stdout.trim().slice(0, 1000);
    if (code === 0 && !signal && !timedOut && version)
      return { providerVersion: version, providerVersionError: null };
    const reason = timedOut ? "timeout" : signal || (code === 0 ? "empty version output" : `exit ${code}`);
    return { providerVersion: null, providerVersionError: [reason, (stderr.trim() || version).slice(0, 1000)].filter(Boolean).join(": ") };
  } catch (error) {
    return { providerVersion: null, providerVersionError: error.message };
  } finally {
    if (probeCwd) rmSync(probeCwd, { recursive: true, force: true });
  }
}
export async function readClarification(dir, stdout = "") {
  let parsed;
  try {
    parsed = JSON.parse(
      await readBoundedFile(join(dir, "clarification.json"), 256 * 1024, "utf8", dir),
    );
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
    const clean = stdout
      .trim()
      .replace(/^```(?:json)?\s*/, "")
      .replace(/\s*```$/, "");
    parsed = JSON.parse(clean);
  }
  const questions = parsed?.questions;
  if (!Array.isArray(questions) || questions.length > MAX_CLARIFICATION_QUESTIONS)
    throw new Error("Clarification must contain a questions array with at most four items");
  return {
    questions: questions.map((item) => {
      const { key, question } = item ?? {};
      if (!CLARIFICATION_TOPICS.includes(key) || typeof question !== "string" ||
          question.length > MAX_CLARIFICATION_QUESTION_LENGTH || !question.trim()) {
        throw new Error("Clarification questions require a known topic and 1–500 characters of question text");
      }
      return { key, question };
    }),
  };
}
