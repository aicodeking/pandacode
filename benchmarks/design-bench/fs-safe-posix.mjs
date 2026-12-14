// POSIX: Python 3 helpers that walk each directory component and act relative to the opened parent descriptor, plus
// the per-arm pinned reader (`openPinnedRoot`, which uses the PowerShell reader on Windows).
import { execFile, spawn } from "node:child_process";
import { tmpdir } from "node:os";
import { createInterface } from "node:readline";
import { promisify } from "node:util";
import path, { join, posix, resolve } from "node:path";
import { existsSync } from "node:fs";
import { buildWindowsPowerShellCommand, buildWindowsSafeReadScript, windowsPathComponents } from "./fs-safe-windows.mjs";

const POSIX_DIRECTORY_SCRIPT = `
import os
import stat
import sys

root = sys.argv[1]
# Resolve only the trusted macOS system aliases, never the caller's ancestors.
if sys.platform == "darwin":
    anchor = "/" + root.split("/")[1]
    if anchor in ("/tmp", "/var", "/etc") and os.path.islink(anchor) and os.readlink(anchor) in ("private" + anchor, "/private" + anchor):
        root = "/private" + root

directory_flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC
def walk_dirs(components, create_from, pinned=None):
    parent = os.open("/", directory_flags) if pinned is None else os.dup(pinned)
    created = False
    try:
        for index, part in enumerate(components):
            created = False
            try:
                child = os.open(part, directory_flags, dir_fd=parent)
            except FileNotFoundError:
                if index < create_from:
                    raise
                try:
                    os.mkdir(part, 0o700, dir_fd=parent)
                    created = True
                except FileExistsError:
                    pass
                child = os.open(part, directory_flags, dir_fd=parent)
            except OSError as error:
                raise OSError(f"Linked or inaccessible directory refused: {part}") from error
            os.close(parent)
            parent = child
            if not stat.S_ISDIR(os.fstat(parent).st_mode):
                raise ValueError(f"Non-directory path refused: {part}")
        return parent, created
    except BaseException:
        os.close(parent)
        raise

root_parts = [part for part in root.split("/") if part]
`;

export const POSIX_ENSURE_DIR = POSIX_DIRECTORY_SCRIPT + `
directory, created = walk_dirs(root_parts, 0)
try:
    info = os.fstat(directory)
    if info.st_uid != os.getuid():
        raise ValueError("Private directory is owned by another user")
    if (created or sys.argv[2] != "1") and stat.S_IMODE(info.st_mode) != 0o700:
        os.fchmod(directory, 0o700)
finally:
    os.close(directory)
`;

const POSIX_AT_SCRIPT = POSIX_DIRECTORY_SCRIPT + `
path = sys.argv[2]
parts = os.path.relpath(path, sys.argv[1]).split(os.sep)
if parts[0] == ".." or parts == ["."]:
    raise ValueError("Path outside root directory")

def open_parent(create=False, pinned=None):
    prefix = root_parts if pinned is None else []
    components = prefix + parts[:-1]
    return walk_dirs(components, len(prefix) if create else len(components), pinned)[0]

name = parts[-1]
`;

const POSIX_READ_FUNCTION = `
def read_file(directory, name, limit):
    try:
        flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_CLOEXEC
        try:
            source = os.open(name, flags, dir_fd=directory)
        except FileNotFoundError:
            raise
        except OSError as error:
            raise OSError(f"Linked or inaccessible file refused: {path}") from error
        try:
            info = os.fstat(source)
            if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
                raise ValueError(f"Linked or non-regular file refused: {path}")
            if info.st_size > limit:
                raise ValueError(f"{path} byte limit exceeded")
            data = bytearray()
            remaining = limit
            while True:
                chunk = os.read(source, min(remaining + 1, 65536))
                if not chunk:
                    break
                remaining -= len(chunk)
                if remaining < 0:
                    raise ValueError(f"{path} byte limit exceeded")
                data.extend(chunk)
            after = os.fstat(source)
            if (any(getattr(info, key) != getattr(after, key) for key in
                    ("st_dev", "st_ino", "st_size", "st_mtime_ns", "st_ctime_ns")) or after.st_nlink != 1 or after.st_size != len(data)):
                raise ValueError(f"File changed during read: {path}")
            return data
        finally:
            os.close(source)
    finally:
        os.close(directory)
`;

const POSIX_READ_AT_SCRIPT = POSIX_AT_SCRIPT + POSIX_READ_FUNCTION + `
try:
    sys.stdout.buffer.write(read_file(open_parent(), name, int(sys.argv[3])))
except FileNotFoundError:
    sys.exit(44)
except (OSError, ValueError) as error:
    sys.exit(str(error))
`;

const POSIX_PINNED_READER = POSIX_AT_SCRIPT + POSIX_READ_FUNCTION + `
import json, base64
directory = open_parent()
arm = sys.argv[3]
arm_directory = os.open(arm, directory_flags, dir_fd=directory) if arm else None
info = os.fstat(directory)
print(str(info.st_dev) + ":" + str(info.st_ino), flush=True)
for line in sys.stdin.buffer:
    path, limit = json.loads(line)
    parts = path.split("/")
    base = directory
    if arm and len(parts) > 1 and parts[0] == arm:
        parts = parts[1:]
        base = arm_directory
    data = read_file(open_parent(pinned=base), parts[-1], limit)
    print(base64.b64encode(data).decode("ascii"), flush=True)
`;

// Each arm owns a single reader. EOF releases the complete chain of kernel handles.
export async function openPinnedRoot(dirPath, arm = "") {
  if (!["", "before", "after"].includes(arm)) throw new Error("Invalid arm directory");
  const root = resolve(dirPath);
  const command = process.platform === "win32"
    ? buildWindowsPowerShellCommand(buildWindowsSafeReadScript(), {
        PANDACODE_PIN_ARM: arm,
        PANDACODE_PIN_ROOT: Buffer.from(JSON.stringify(windowsPathComponents(root, join(root, "placeholder")))).toString("base64"),
      })
    : {
        command: existsSync("/usr/bin/python3") ? "/usr/bin/python3" : "python3",
        args: ["-I", "-c", POSIX_PINNED_READER, root, join(root, "placeholder"), arm],
        env: posixPythonEnvironment(),
      };
  const child = spawn(command.command, command.args, { cwd: tmpdir(), env: command.env, windowsHide: true });
  let diagnostic = "";
  child.stderr.on("data", chunk => { diagnostic = (diagnostic + chunk).slice(-4096); });
  child.stdin.on("error", () => {});
  const lines = createInterface({ input: child.stdout, crlfDelay: Infinity })[Symbol.asyncIterator]();
  const done = new Promise(resolve => {
    child.once("error", error => resolve(error));
    child.once("close", code => resolve(code === 0 ? null : new Error(diagnostic.trim() || "Pinned directory reader failed")));
  });
  async function reply() {
    const line = await lines.next();
    if (line.done) throw await done || new Error("Pinned directory reader exited");
    return line.value;
  }
  const close = async () => { child.stdin.end(); await done; };
  try {
    const identity = await reply();
    return { identity, close, async read(path, limit) {
      if (!Number.isSafeInteger(limit) || limit < 0 || typeof path !== "string" ||
          path.split("/").some(part => !part || part === "." || part === ".." || /[\\:\x00-\x1f]/.test(part)) ||
          (process.platform === "win32" && path.split("/").some(part => /[*?"<>|]|[. ]$/.test(part))))
        throw new Error("Unsafe relative file path or limit");
      child.stdin.write(JSON.stringify([path, limit]) + "\n");
      return Buffer.from(await reply(), "base64");
    } };
  } catch (error) { await close(); throw error; }
}

export const execFileAsync = promisify(execFile);
const POSIX_PYTHON_ENV_ALLOWLIST = new Set(["PATH", "TMPDIR", "TEMP", "TMP"]);

function filterPosixAbsolutePathEntries(pathValue) {
  if (typeof pathValue !== "string" || !pathValue) return "";
  return pathValue
    .split(posix.delimiter)
    .filter(entry => entry.length > 0 && posix.isAbsolute(entry))
    .join(posix.delimiter);
}

export function posixPythonEnvironment(source = process.env) {
  const env = { LC_ALL: "C" };
  for (const [key, value] of Object.entries(source || {})) {
    if (value === undefined || !POSIX_PYTHON_ENV_ALLOWLIST.has(key)) continue;
    if (key === "PATH") {
      const sanitized = filterPosixAbsolutePathEntries(value);
      // Never forward an empty PATH string; POSIX execvp treats PATH="" as CWD.
      if (sanitized) env.PATH = sanitized;
    } else {
      env[key] = value;
    }
  }
  return env;
}

export function posixPythonOptions(extra = {}, source = process.env) {
  return { ...extra, cwd: tmpdir(), env: posixPythonEnvironment(source) };
}

export async function runPython(run, args, extraOptions = {}) {
  const options = posixPythonOptions(extraOptions);
  try { return await run("/usr/bin/python3", args, options); }
  catch (error) {
    if (error.code !== "ENOENT") throw error;
    return run("python3", args, options);
  }
}

export async function readPosixFile(root, target, maxBytes) {
  const args = ["-I", "-c", POSIX_READ_AT_SCRIPT, root, target, String(maxBytes)];
  try {
    const { stdout } = await runPython(execFileAsync, args, {
      encoding: "buffer",
      maxBuffer: Math.max(maxBytes, 65536),
    });
    return stdout;
  } catch (error) {
    if (error.code === 44)
      throw Object.assign(new Error(`File not found: ${target}`, { cause: error }), { code: "ENOENT" });
    if (error.code === "ENOENT")
      throw new Error("Python 3 is required for rooted reads", { cause: error });
    throw new Error(error.stderr?.toString().trim() || "Safe read failed", { cause: error });
  }
}

// Rename and remove only identified snapshot directories inside an opened base.
// fchdir also anchors shutil.rmtree on macOS Python versions without its dir_fd option.
const POSIX_FINISH_SNAPSHOT = POSIX_AT_SCRIPT + `
import shutil, uuid
os.fchdir(open_parent())
stage, identity, previous, action = sys.argv[3:]
def directory_id(entry):
    info = os.stat(entry, follow_symlinks=False)
    if not stat.S_ISDIR(info.st_mode):
        raise ValueError("Expected a snapshot directory")
    return str(info.st_dev) + ":" + str(info.st_ino)
if directory_id(stage) != identity:
    raise ValueError("Snapshot staging directory changed")
if action == "discard":
    shutil.rmtree(stage)
else:
    backup = ".previous-" + uuid.uuid4().hex
    if previous:
        if directory_id("workspace") != previous:
            raise ValueError("Previous snapshot changed")
        os.rename("workspace", backup)
    elif os.path.lexists("workspace"):
        raise ValueError("Snapshot destination already exists")
    try:
        os.rename(stage, "workspace")
    except BaseException:
        if previous:
            os.rename(backup, "workspace")
        raise
    if previous and directory_id(backup) == previous:
        shutil.rmtree(backup)
`;

export async function finishPosixSnapshot(base, stage, identity, previous, action) {
  const args = ["-I", "-c", POSIX_FINISH_SNAPSHOT, resolve(base), join(resolve(base), "workspace"),
    path.basename(stage), identity, previous || "", action];
  await runPython(execFileAsync, args);
}

export const POSIX_WRITE_AT_SCRIPT = POSIX_AT_SCRIPT + `
import uuid

directory = open_parent(create=True)
temp = ".bench-" + uuid.uuid4().hex + ".tmp"
stage = ".stage-" + uuid.uuid4().hex
stage_fd = None
stage_identity = None
identity = None

def check_destination():
    try:
        info = os.stat(name, dir_fd=directory, follow_symlinks=False)
    except FileNotFoundError:
        return
    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
        raise ValueError(f"Linked or non-regular file refused: {path}")

def matches(parent, entry):
    try:
        info = os.stat(entry, dir_fd=parent, follow_symlinks=False)
    except FileNotFoundError:
        return False
    return info.st_nlink == 1 and (info.st_dev, info.st_ino) == identity

try:
    check_destination()
    os.mkdir(stage, 0o700, dir_fd=directory)
    stage_identity = os.stat(stage, dir_fd=directory, follow_symlinks=False)
    stage_fd = os.open(stage, directory_flags, dir_fd=directory)
    opened = os.fstat(stage_fd)
    if (not os.path.samestat(stage_identity, opened) or opened.st_uid != os.geteuid()
            or stat.S_IMODE(opened.st_mode) != 0o700):
        raise ValueError("Staging directory identity or permissions changed")
    with os.fdopen(os.open(temp, os.O_WRONLY | os.O_CREAT | os.O_EXCL |
                           os.O_NOFOLLOW | os.O_CLOEXEC, 0o600, dir_fd=stage_fd), "wb") as target:
        info = os.fstat(target.fileno())
        identity = (info.st_dev, info.st_ino)
        # An explicit end frame distinguishes completion from a broken input stream.
        while True:
            header = sys.stdin.buffer.read(4)
            if len(header) != 4:
                raise ValueError("Incomplete write input")
            remaining = int.from_bytes(header, "big")
            if not remaining:
                break
            while remaining:
                chunk = sys.stdin.buffer.read(min(remaining, 65536))
                if not chunk:
                    raise ValueError("Incomplete write input")
                target.write(chunk)
                remaining -= len(chunk)
        target.flush()
        os.fsync(target.fileno())
        check_destination()
        if not matches(stage_fd, temp):
            raise ValueError("Temporary file identity changed")
        os.rename(temp, name, src_dir_fd=stage_fd, dst_dir_fd=directory)
        if not matches(directory, name):
            raise ValueError("Published file identity changed")
finally:
    try:
        if stage_fd is not None and identity is not None and matches(stage_fd, temp):
            os.unlink(temp, dir_fd=stage_fd)
        if stage_identity is not None:
            try:
                current = os.stat(stage, dir_fd=directory, follow_symlinks=False)
                if os.path.samestat(current, stage_identity):
                    os.rmdir(stage, dir_fd=directory)
            except FileNotFoundError:
                pass
    finally:
        if stage_fd is not None:
            os.close(stage_fd)
        os.close(directory)
`;
