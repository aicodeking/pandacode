// Bounded, link-refusing file reads and atomic writes shared by the runner, audit and report. Platform helpers live in
// fs-safe-posix.mjs and fs-safe-windows.mjs; this module keeps the public API.
import { execFile } from "node:child_process";
import { tmpdir } from "node:os";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import path, { dirname, resolve, relative, isAbsolute, join, win32 } from "node:path";
import { constants } from "node:fs";
import { lstat, open, opendir, realpath } from "node:fs/promises";
import { execFileAsync, POSIX_ENSURE_DIR, POSIX_WRITE_AT_SCRIPT, readPosixFile, runPython } from "./fs-safe-posix.mjs";
import {
  buildWindowsPowerShellCommand,
  buildWindowsSafeWriteScript,
  readWindowsHandleFile,
  WINDOWS_ENSURE_DIR,
  windowsPathComponents,
} from "./fs-safe-windows.mjs";

export { finishPosixSnapshot, openPinnedRoot, POSIX_WRITE_AT_SCRIPT, posixPythonEnvironment, posixPythonOptions } from "./fs-safe-posix.mjs";
export {
  buildWindowsBrowserJobCommand,
  buildWindowsPowerShellCommand,
  buildWindowsSafeReadScript,
  buildWindowsSafeWriteScript,
  sampleWindowsBrowserJobRssBytes,
  windowsReadError,
} from "./fs-safe-windows.mjs";


const UTF8_ENCODINGS = new Set(["utf8", "utf-8"]);

/** Strict UTF-8 decoding: malformed bytes throw instead of becoming U+FFFD. */
export function decodeUtf8(bytes, label = "File") {
  try {
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(bytes);
  } catch (error) {
    throw new TypeError(`${label} is not valid UTF-8`, { cause: error });
  }
}

const decodeBytes = (bytes, encoding, label) =>
  !encoding ? bytes : UTF8_ENCODINGS.has(String(encoding).toLowerCase()) ? decodeUtf8(bytes, label) : bytes.toString(encoding);

/** Bounded descriptor reads with kernel-relative traversal for POSIX roots. */
export async function readBoundedFile(path, maxBytes, encoding, rootDir) {
  if (!Number.isSafeInteger(maxBytes) || maxBytes < 0)
    throw new RangeError("File byte limit must be a nonnegative safe integer");
  if (process.platform === "win32") {
    const bytes = await readWindowsHandleFile(path, maxBytes, rootDir ?? dirname(resolve(path)));
    return decodeBytes(bytes, encoding, path);
  }
  if (rootDir) {
    const bytes = await readPosixFile(resolve(rootDir), resolve(path), maxBytes);
    return decodeBytes(bytes, encoding, path);
  }
  const source = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const stat = await source.stat({ bigint: true });
    const linkStat = await lstat(path, { bigint: true });
    if (linkStat.isSymbolicLink() || linkStat.dev !== stat.dev || linkStat.ino !== stat.ino)
      throw new Error(`File identity changed: ${path}`);
    if (!stat.isFile() || stat.nlink !== 1n)
      throw new Error(`Linked or non-regular file refused: ${path}`);
    if (stat.size > maxBytes) throw new Error(`${path} byte limit exceeded`);
    // One extra byte catches growth after stat without an unbounded readFile.
    const buffer = Buffer.alloc(maxBytes + 1);
    let size = 0;
    while (size < buffer.length) {
      const { bytesRead } = await source.read(buffer, size, buffer.length - size, null);
      if (!bytesRead) break;
      size += bytesRead;
      if (size > maxBytes) throw new Error(`${path} byte limit exceeded`);
    }
    const after = await source.stat({ bigint: true });
    if (after.nlink !== 1n || ["dev", "ino", "size", "mtimeNs", "ctimeNs"].some(key => stat[key] !== after[key]) || after.size !== BigInt(size))
      throw new Error(`File changed during read: ${path}`);
    const bytes = buffer.subarray(0, size);
    return encoding ? decodeBytes(bytes, encoding, path) : Buffer.from(bytes);
  } finally {
    await source.close();
  }
}

/** Bound the inventory before callers filter or read any artifacts. */
export async function readBoundedDirEntries(dir, maxEntries = 100) {
  const entries = [];
  const handle = await opendir(dir);
  for await (const entry of handle) {
    // Leaving the async iterator closes the directory, including on error.
    if (entries.length === maxEntries)
      throw new Error(`Design directory exceeds entry limit (${maxEntries})`);
    entries.push(entry);
  }
  return entries;
}

/** Check a directory itself; callers choose which ancestor directories to check. */
export async function validateNoLinksDir(dir) {
  const stat = await lstat(dir);
  if (stat.isSymbolicLink() || !stat.isDirectory())
    throw new Error(`Linked or non-directory path refused: ${dir}`);
  return stat;
}

/** Create a private output directory, optionally preserving an existing caller-owned one. */
export async function ensurePrivateDir(dir, { preserveExisting = false } = {}) {
  const root = resolve(dir);
  if (process.platform === "win32") {
    // PinParent walks the drive/share one component at a time, refuses all
    // reparse attributes, and holds every ancestor against rename.
    const target = windowsPathComponents(root, join(root, "placeholder"));
    const wrapper = buildWindowsPowerShellCommand(WINDOWS_ENSURE_DIR, {
      PANDACODE_BENCH_DIR: Buffer.from(JSON.stringify(target)).toString("base64"),
    });
    await execFileAsync(wrapper.command, wrapper.args, { cwd: tmpdir(), env: wrapper.env, windowsHide: true });
    return;
  }
  await runPython(execFileAsync, ["-I", "-c", POSIX_ENSURE_DIR, root, preserveExisting ? "1" : "0"]);
}

export async function validatePathAncestors(targetPath, rootDir) {
  const root = resolve(rootDir), parent = dirname(resolve(targetPath));
  const rel = relative(root, parent);
  if (isAbsolute(rel) || rel === ".." || rel.startsWith("../") || rel.startsWith("..\\"))
    throw new Error("Path outside root directory");
  await validateNoLinksDir(root);
  let current = root;
  for (const part of rel.split(/[\\/]/).filter(Boolean)) {
    current = join(current, part);
    await validateNoLinksDir(current);
  }
  const canonicalRoot = await realpath(root), canonicalParent = await realpath(parent);
  const canonicalRel = relative(canonicalRoot, canonicalParent);
  if (isAbsolute(canonicalRel) || canonicalRel === ".." || canonicalRel.startsWith("../") || canonicalRel.startsWith("..\\"))
    throw new Error("Parent outside root directory");
}

async function runFramedWriter(executable, args, data, options = {}) {
  let child;
  const done = new Promise((resolve, reject) => {
    child = execFile(executable, args, options,
      (error, _stdout, stderr) => {
        if (error?.code === "ENOENT") reject(error);
        else if (error) reject(new Error(stderr.trim() || "Safe write failed", { cause: error }));
        else resolve();
      });
  });
  async function* frames() {
    const input = typeof data === "string" || ArrayBuffer.isView(data) ? [data] : data;
    for await (const value of input) {
      const bytes = typeof value === "string" ? Buffer.from(value) : Buffer.from(value.buffer, value.byteOffset, value.byteLength);
      if (!bytes.length) continue;
      const header = Buffer.alloc(4);
      header.writeUInt32BE(bytes.length);
      yield header;
      yield bytes;
    }
    yield Buffer.alloc(4);
  }
  const transferred = new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("spawn", () => pipeline(Readable.from(frames()), child.stdin).then(resolve, reject));
  });
  const [result, transfer] = await Promise.allSettled([done, transferred]);
  if (result.status === "rejected") throw result.reason;
  if (transfer.status === "rejected") throw transfer.reason;
}

export async function writeSafeFile(path, data, rootDir) {
  const target = resolve(path);
  const root = rootDir ? resolve(rootDir) : dirname(target);
  if (process.platform !== "win32") {
    const args = ["-I", "-c", POSIX_WRITE_AT_SCRIPT, root, target];
    await runPython((executable, args, options) => runFramedWriter(executable, args, data, options), args);
    return;
  }
  const wrapper = buildWindowsPowerShellCommand(buildWindowsSafeWriteScript(), {
    PANDACODE_BENCH_CREATE_FROM: String(windowsPathComponents(root, target).length - relative(root, target).split(win32.sep).length),
    PANDACODE_BENCH_WRITE_TARGET: Buffer.from(JSON.stringify(windowsPathComponents(root, target))).toString("base64"),
  });
  await runFramedWriter(wrapper.command, wrapper.args, data, { cwd: tmpdir(), env: wrapper.env, windowsHide: true });
}
export function pathsOverlap(left, right, pathModule = path) {
  const contains = (parent, child) => {
    const rel = pathModule.relative(parent, child);
    return !pathModule.isAbsolute(rel) && rel !== ".." && !rel.startsWith("../") && !rel.startsWith("..\\");
  };
  return contains(left, right) || contains(right, left);
}

export async function assertDisjointPaths(a, b) {
  const canonical = async path => {
    try { return await realpath(path); }
    catch (error) { if (error.code !== "ENOENT") throw error; return resolve(path); }
  };
  const [left, right] = await Promise.all([canonical(a), canonical(b)]);
  if (pathsOverlap(left, right))
    throw new Error("Provider workspace and log directory must be disjoint (no overlap)");
}
