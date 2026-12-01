import { randomBytes } from "node:crypto";
import { chmodSync, chownSync, closeSync, fsyncSync, openSync, renameSync, unlinkSync, writeSync } from "node:fs";
import { ID_FILE_MODE, SECRET_FILE_MODE } from "./config.ts";

/**
 * `--id-file`: the relay id (one line), an informational label for local tooling and logs. The id is
 * public (GET /v1/relay serves it), so the file authenticates nothing and nothing relies on it to
 * identify an endpoint; only TLS or the SSH host key does. Mode 0640, group `gid` when given.
 * Written to a temp file and renamed, so readers never see half a line.
 */
export function writeIdFile(path: string, relayId: string, gid?: number): void {
  writeGroupFile(path, `${relayId}\n`, ID_FILE_MODE, gid, "id file");
}

/**
 * `--secret-file`: the relay's connect secret (one line, 43 base64url characters), mode 0640, group `gid`
 * (the tunnel group). PandaCode reads it over SSH and presents it with `POST /v1/pair/start` on the tunnel
 * socket; only such requests are approved without a code. Same atomic write as the id file.
 */
export function writeSecretFile(path: string, secret: string, gid?: number): void {
  writeGroupFile(path, `${secret}\n`, SECRET_FILE_MODE, gid, "secret file");
}

function writeGroupFile(path: string, content: string, mode: number, gid: number | undefined, what: string): void {
  const tmp = `${path}.${process.pid}.${randomBytes(6).toString("hex")}.tmp`;
  let fd: number | undefined;
  try {
    // Created 0600 and widened only after the group is set, so no other group ever sees the content.
    fd = openSync(tmp, "wx", 0o600);
    writeSync(fd, content);
    fsyncSync(fd);
    closeSync(fd);
    fd = undefined;
    if (gid !== undefined) chownSync(tmp, -1, gid);
    // openSync's mode is filtered by the umask; set it exactly.
    chmodSync(tmp, mode);
    renameSync(tmp, path);
  } catch (err) {
    if (fd !== undefined) {
      try { closeSync(fd); } catch { /* already closed */ }
    }
    try { unlinkSync(tmp); } catch { /* never created or already gone */ }
    throw new Error(`cannot write the ${what} ${path}: ${err instanceof Error ? err.message : String(err)}`);
  }
}
