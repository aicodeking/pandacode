import { readFileSync } from "node:fs";
import { type AdminCommand, closeAdminSocket, adminRequest, startAdminSocket } from "./admin.ts";
import type { DeviceInput } from "../src/validate.ts";
import { SELFHOST_VERSION } from "./config.ts";
import { isLoopback } from "./http.ts";
import { type AdminOptions, parseOptions, type ServeOptions, USAGE } from "./options.ts";
import { printAdmin } from "./print-admin.ts";
import { writeIdFile, writeSecretFile } from "./identity.ts";
import { createRelay } from "./server.ts";
import { openStore } from "./store.ts";
import { resolveGroupId } from "./unix-socket.ts";

/** Entry point of the bundled `pandaos-relay.mjs`: `serve` (default) or an admin command. */

async function serve(o: ServeOptions): Promise<void> {
  const store = openStore(o.stateDir);
  const tls = o.tlsCert && o.tlsKey ? { cert: readFileSync(o.tlsCert), key: readFileSync(o.tlsKey) } : undefined;
  const relay = createRelay({
    store,
    name: o.name,
    publicHosts: o.publicHosts,
    tls,
    pushEnv: {
      APNS_KEY: process.env.APNS_KEY, APNS_KEY_ID: process.env.APNS_KEY_ID, APNS_TEAM_ID: process.env.APNS_TEAM_ID,
      APNS_TOPIC: process.env.APNS_TOPIC, FCM_SERVICE_ACCOUNT: process.env.FCM_SERVICE_ACCOUNT, FCM_PROJECT_ID: process.env.FCM_PROJECT_ID,
    },
  });
  // Resolve groups before binding anything, so a typo fails fast with nothing half started.
  const tunnelGid = o.tunnelGroup ? resolveGroupId(o.tunnelGroup) : undefined;
  const proxyGid = o.proxyGroup ? resolveGroupId(o.proxyGroup) : undefined;
  const hostGid = o.hostGroup ? resolveGroupId(o.hostGroup) : undefined;
  if (o.idFile) writeIdFile(o.idFile, relay.relayId, tunnelGid);
  const secretFile = o.secretFile;
  if (secretFile) writeSecretFile(secretFile, relay.connectSecret, tunnelGid);
  // `rotate-connect-secret` rewrites the file in place (same mode and group), so PandaCode reads the new one.
  const admin = await startAdminSocket(relay, o.adminSocket, {
    connectSecretRotated: secretFile ? (secret) => writeSecretFile(secretFile, secret, tunnelGid) : undefined,
  });
  if (o.tunnelSocket) await relay.listenTunnel(o.tunnelSocket, tunnelGid);
  if (o.proxySocket) await relay.listenProxy(o.proxySocket, proxyGid);
  if (o.hostSocket) await relay.listenHost(o.hostSocket, hostGid);
  const addr = await relay.listen(o.port, o.host);
  const scheme = tls ? "https" : "http";
  const shown = addr.family === "IPv6" ? `[${addr.address}]` : addr.address;
  console.log(`pandaos-relay ${SELFHOST_VERSION} "${o.name}" listening on ${scheme}://${shown}:${addr.port}`);
  console.log(`relay id ${relay.relayId}; id label ${relay.fingerprint}${o.idFile ? `; id file ${o.idFile}` : ""}${o.secretFile ? `; secret file ${o.secretFile}` : ""}`);
  if (o.tunnelSocket) {
    console.log(`SSH tunnel socket ${o.tunnelSocket}${o.tunnelGroup ? ` (group ${o.tunnelGroup})` : ""}: ${o.secretFile
      ? "requests started there with the connect secret are approved without a code"
      : "no --secret-file, so approval there needs a code too"}`);
  }
  if (o.proxySocket) console.log(`proxy socket ${o.proxySocket}${o.proxyGroup ? ` (group ${o.proxyGroup})` : ""}: X-Forwarded-For trusted`);
  if (o.hostSocket) console.log(`host socket ${o.hostSocket}${o.hostGroup ? ` (group ${o.hostGroup})` : ""}: this server's PandaCode host, no pairing`);
  console.log(`state ${store.path}; admin socket ${o.adminSocket}; accepted hosts: localhost, 127.0.0.1, [::1]${o.publicHosts.map((h) => `, ${h}`).join("")}`);
  if (!tls && !isLoopback(addr.address)) {
    console.warn("warning: plain HTTP on a non-loopback address. Put a TLS proxy in front (on loopback) or use an SSH tunnel.");
  }
  let stopping = false;
  const stop = async (signal: string) => {
    if (stopping) return;
    stopping = true;
    console.log(`${signal}: shutting down`);
    await Promise.allSettled([relay.close(), closeAdminSocket(admin, o.adminSocket)]);
    process.exit(0);
  };
  process.on("SIGINT", () => void stop("SIGINT"));
  process.on("SIGTERM", () => void stop("SIGTERM"));
}

/** The admin socket line for a parsed admin command line. */
function adminCommand(o: AdminOptions): AdminCommand {
  if (o.command === "revoke" || o.command === "deny" || o.command === "approve-code") return { cmd: o.command, id: o.id ?? "" };
  if (o.command === "approve") return { cmd: "approve", id: o.id ?? "", grant: o.grant ?? "none" };
  if (o.command === "sign-in-host") {
    let device: unknown;
    try {
      device = JSON.parse(o.id ?? "");
    } catch {
      throw new Error('sign-in-host needs the device as JSON: {"id","name","platform","publicKey"}');
    }
    // The relay validates it (parseAdminCommand); a bad device comes back as an error reply.
    return { cmd: "sign-in-host", device: device as DeviceInput };
  }
  return { cmd: o.command };
}

async function main(argv: string[]): Promise<void> {
  const o = parseOptions(argv, process.env);
  if (o.mode === "help") return console.log(USAGE);
  if (o.mode === "version") return console.log(SELFHOST_VERSION);
  if (o.mode === "serve") return serve(o);
  const command = adminCommand(o);
  let reply: Record<string, unknown>;
  try {
    reply = await adminRequest(o.adminSocket, command);
  } catch (err) {
    const code = (err as NodeJS.ErrnoException).code;
    if (code === "EACCES") throw new Error(`permission denied on ${o.adminSocket}; run with sudo`);
    if (code === "ENOENT" || code === "ECONNREFUSED") throw new Error(`the relay is not running (no admin socket at ${o.adminSocket})`);
    throw err;
  }
  printAdmin(o, reply);
}

main(process.argv.slice(2)).catch((err: unknown) => {
  console.error(`pandaos-relay: ${err instanceof Error ? err.message : String(err)}`);
  process.exit(1);
});
