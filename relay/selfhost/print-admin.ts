import { displayText as t } from "../src/validate.ts";
import type { AdminOptions } from "./options.ts";

/**
 * Prints an admin reply for a terminal. Every value that came from a device (name, platform) or the relay is
 * passed through `displayText` (`t`): a C0/C1 or bidi control in a name stored before validation refused them
 * must not reorder, hide or recolour what the admin reads. `--json` output is JSON-escaped by JSON.stringify.
 */
export function printAdmin(o: Pick<AdminOptions, "json" | "command">, reply: Record<string, unknown>, log: (line: string) => void = console.log): void {
  if (o.json) return log(JSON.stringify(reply, null, 2));
  if (reply.ok !== true) throw new Error(t(reply.error ?? "the relay refused the command"));
  // For scripts: one JSON line with what a successful POST /v1/auth/code returns.
  if (o.command === "sign-in-host") return log(JSON.stringify({ token: reply.token, account: reply.account, relay: reply.relay }));
  if (o.command === "pair" || o.command === "enroll-host") {
    const minutes = Math.round(Number(reply.expiresIn) / 60);
    log(o.command === "pair" ? `Pairing code: ${t(reply.code)}` : `Host enrollment code: ${t(reply.code)}`);
    log(o.command === "pair"
      ? `Type it on the PandaCode pairing page within ${minutes} minutes. It works once, on whichever request it is typed into, and not over SSH; prefer \`approve-code <request-id>\`.`
      : `Give it to the headless host within ${minutes} minutes (POST /v1/auth/code). It works once.`);
    return;
  }
  if (o.command === "approve-code") {
    const r = reply.request as Record<string, unknown>;
    log(`Pairing code for "${t(r.name)}" (${t(r.platform)}, device ${t(r.id)}) from ${t(r.from)}: ${t(reply.code)}`);
    log(`Key fingerprint ${t(r.fingerprint)}: check it matches the one PandaCode shows.`);
    return log(`Type it on that request's approval page within ${Math.round(Number(reply.expiresIn) / 60)} minutes. It approves only that request and works once.`);
  }
  if (o.command === "approve") {
    const r = reply.request as Record<string, unknown>;
    log(`Approved "${t(r.name)}" (${t(r.platform)}, device ${t(r.id)}) from ${t(r.from)}, key ${t(r.fingerprint)}.`);
    return log(reply.granted
      ? "It gets Control on this server's PandaCode host once it signs in."
      : `It has no access on this server's PandaCode host yet: once it has opened the server, grant it (panda-connect grant ${t(r.id)} control).`);
  }
  if (o.command === "delete-account") return log("Account deleted: every device was removed.");
  if (o.command === "revoke") {
    // Older relays answer a bare `{ok:true}`: a device was revoked.
    const head = reply.revoked === false ? "No device with that id was signed in." : "Revoked.";
    return log(`${head}${withdrawnNote(Number(reply.withdrawn ?? 0))}`);
  }
  if (o.command === "deny" || o.command === "clear") {
    return log(`Denied ${Number(reply.denied)} pairing request${reply.denied === 1 ? "" : "s"}.${withdrawnNote(Number(reply.withdrawn ?? 0))}`);
  }
  if (o.command === "rotate-connect-secret") {
    log(reply.secretFile ? "Connect secret replaced and the secret file rewritten." : "Connect secret replaced (no --secret-file to rewrite).");
    const denied = Number(reply.deniedRequests);
    const dropped = Number(reply.droppedApproved ?? 0);
    const deniedNote = denied > 0 ? ` ${denied} waiting SSH pairing request${denied === 1 ? " was" : "s were"} denied.` : "";
    const droppedNote = withdrawnNote(dropped, " (codeless, or carrying a Control grant)");
    const cleared = Number(reply.clearedOffers ?? 0);
    const clearedNote = cleared > 0 ? ` ${cleared} Control grant offer${cleared === 1 ? " was" : "s were"} withdrawn.` : "";
    return log(`Devices stay signed in.${deniedNote}${droppedNote}${clearedNote}`);
  }
  if (o.command === "devices") {
    const devices = reply.devices as Array<Record<string, unknown>>;
    if (devices.length === 0) return log("No devices.");
    for (const r of devices) log(`${t(r.id)}  ${t(r.name)} (${t(r.platform)}, ${r.online ? (r.host ? "online, host" : "online") : "offline"})  key ${t(r.fingerprint)}`);
    return;
  }
  const requests = reply.requests as Array<Record<string, unknown>>;
  if (requests.length === 0) return log("No pairing requests waiting.");
  for (const r of requests) {
    log(`${t(r.requestId)}  ${t(r.name)} (${t(r.platform)}, device ${t(r.id)}) from ${t(r.from)}${r.codeless ? ", no code needed" : ""}  key ${t(r.fingerprint)}  expires in ${Number(r.expiresIn)}s`);
  }
}

/** ` Withdrew 1 approved request waiting for collection: it will not sign in.` (empty for none). */
function withdrawnNote(n: number, what = ""): string {
  if (!(n > 0)) return "";
  return ` Withdrew ${n} approved request${n === 1 ? "" : "s"} waiting for collection${what}: ${n === 1 ? "it" : "they"} will not sign in.`;
}
