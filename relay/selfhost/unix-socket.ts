import { execFileSync } from "node:child_process";
import { chmodSync, chownSync, lstatSync, readFileSync, unlinkSync } from "node:fs";
import type { Server } from "node:net";

/** Unix socket helpers shared by the admin, tunnel and proxy sockets. */

const GROUP_NAME = /^[A-Za-z_][A-Za-z0-9_.-]{0,31}$/;

export const isGroupSpec = (v: string): boolean => /^\d{1,10}$/.test(v) || GROUP_NAME.test(v);

/** Removes a leftover socket file from a previous run (only if it is a socket). */
export function removeStaleSocket(path: string): void {
  try {
    if (lstatSync(path).isSocket()) unlinkSync(path);
    else throw new Error(`${path} exists and is not a socket`);
  } catch (err) {
    if ((err as NodeJS.ErrnoException).code !== "ENOENT") throw err;
  }
}

function groupFromFile(name: string, groupFile: string): number | null {
  let text: string;
  try {
    text = readFileSync(groupFile, "utf8");
  } catch {
    return null;
  }
  for (const line of text.split("\n")) {
    const [entry, , gid] = line.split(":");
    if (entry === name && gid !== undefined && /^\d+$/.test(gid)) return Number(gid);
  }
  return null;
}

function groupFromGetent(name: string): number | null {
  try {
    const out = execFileSync("getent", ["group", name], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"], timeout: 5000 });
    const gid = out.split(":")[2];
    return gid !== undefined && /^\d+$/.test(gid) ? Number(gid) : null;
  } catch {
    return null;
  }
}

/** A numeric gid, or a group name looked up in `groupFile` (then `getent`, for NSS/LDAP groups). */
export function resolveGroupId(spec: string, groupFile = "/etc/group"): number {
  if (/^\d+$/.test(spec)) return Number(spec);
  if (!GROUP_NAME.test(spec)) throw new Error(`invalid group name ${JSON.stringify(spec)}`);
  const gid = groupFromFile(spec, groupFile) ?? groupFromGetent(spec);
  if (gid === null) throw new Error(`unknown group ${JSON.stringify(spec)}`);
  return gid;
}

/**
 * Listens on a Unix socket created with exactly `mode` (the umask covers the bind; chmod makes sure),
 * then hands it to group `gid` when given. Replaces a stale socket file left by a previous run.
 */
export function listenUnix(server: Server, path: string, mode: number, gid?: number): Promise<void> {
  removeStaleSocket(path);
  return new Promise((resolve, reject) => {
    const previous = process.umask(0o777 & ~mode);
    const onError = (err: Error) => {
      process.umask(previous);
      reject(err);
    };
    server.once("error", onError);
    server.listen(path, () => {
      process.umask(previous);
      server.off("error", onError);
      try {
        if (gid !== undefined) chownSync(path, -1, gid);
        chmodSync(path, mode);
      } catch (err) {
        server.close();
        return reject(err);
      }
      resolve();
    });
  });
}
