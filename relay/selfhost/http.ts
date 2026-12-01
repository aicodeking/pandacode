import type { IncomingMessage, ServerResponse } from "node:http";
import { isIP } from "node:net";
import { Readable } from "node:stream";
import { readJsonCapped } from "../src/body.ts";

/** Small Node HTTP helpers: JSON replies, capped bodies, client address, Host allowlist. */

const BASE_HEADERS = { "cache-control": "no-store", "x-content-type-options": "nosniff" } as const;

export function sendJson(res: ServerResponse, status: number, body: unknown, headers: Record<string, string> = {}): void {
  const data = JSON.stringify(body);
  res.writeHead(status, { ...BASE_HEADERS, "content-type": "application/json", "content-length": Buffer.byteLength(data), ...headers });
  res.end(data);
}

export const sendError = (res: ServerResponse, status: number, error: string, headers: Record<string, string> = {}) =>
  sendJson(res, status, { error }, headers);

export function sendHtml(res: ServerResponse, status: number, html: string, headers: Record<string, string> = {}): void {
  res.writeHead(status, { ...BASE_HEADERS, "content-type": "text/html; charset=utf-8", "content-length": Buffer.byteLength(html), ...headers });
  res.end(html);
}

/** Whether a POST carries `Content-Type: application/json` (parameters such as charset allowed). */
export const isJsonContentType = (req: IncomingMessage): boolean => /^application\/json\s*(;|$)/i.test(req.headers["content-type"] ?? "");

/** Reads a JSON body through the Worker's streaming cap (src/body.ts). */
export function readJson(req: IncomingMessage, max: number): ReturnType<typeof readJsonCapped> {
  const declared = Number(req.headers["content-length"] ?? "0");
  if (Number.isFinite(declared) && declared > max) return Promise.resolve("too-large");
  const body = Readable.toWeb(req) as unknown as ReadableStream<Uint8Array>;
  const init = { method: "POST", body, duplex: "half" } as RequestInit;
  return readJsonCapped(new Request("http://relay.invalid/", init), max);
}

/** Reads a small text body; "too-large" once it passes `max` bytes (the rest is drained, not buffered). */
export function readText(req: IncomingMessage, max: number): Promise<string | "too-large"> {
  const declared = Number(req.headers["content-length"] ?? "0");
  if (Number.isFinite(declared) && declared > max) {
    req.resume();
    return Promise.resolve("too-large");
  }
  return new Promise((resolve, reject) => {
    let chunks: Buffer[] = [];
    let total = 0;
    let over = false;
    req.on("data", (chunk: Buffer) => {
      if (over) return;
      total += chunk.byteLength;
      if (total > max) {
        over = true;
        chunks = [];
        return resolve("too-large");
      }
      chunks = [...chunks, chunk];
    });
    req.on("end", () => { if (!over) resolve(Buffer.concat(chunks).toString("utf8")); });
    req.on("error", reject);
  });
}

export function isLoopback(addr: string | undefined): boolean {
  if (!addr) return false;
  const a = addr.startsWith("::ffff:") ? addr.slice(7) : addr;
  return a === "::1" || (isIP(a) === 4 && a.startsWith("127."));
}

/**
 * Where a request came in:
 * - `tcp`: the `--listen` address. X-Forwarded-For is ignored; the peer address is the client.
 * - `tunnel`: `--tunnel-socket`, reached through an authenticated SSH tunnel. Nothing forwarded is trusted.
 * - `proxy`: `--proxy-socket`, for a reverse proxy (Caddy). The only place X-Forwarded-For counts.
 */
export type ListenerKind = "tcp" | "tunnel" | "proxy";

/** Placeholder addresses for Unix-socket peers that have no IP. */
export const TUNNEL_PEER = "ssh-tunnel";
export const PROXY_PEER = "proxy";

/** Rightmost X-Forwarded-For entry (the one the proxy itself appended), if it is an IP. */
function forwardedFor(req: IncomingMessage): string | null {
  const xff = req.headers["x-forwarded-for"];
  const last = (Array.isArray(xff) ? xff.join(",") : xff ?? "").split(",").map((s) => s.trim()).filter(Boolean).pop();
  return last && isIP(last) ? last : null;
}

/** The client address as far as this listener can know it. */
export function clientIp(req: IncomingMessage, via: ListenerKind): string {
  if (via === "tunnel") return TUNNEL_PEER;
  if (via === "proxy") return forwardedFor(req) ?? PROXY_PEER;
  return req.socket.remoteAddress ?? "unknown";
}

/** The 8 16-bit groups of a valid IPv6 address (zone id dropped, embedded IPv4 folded in); null if not IPv6. */
export function ipv6Groups(addr: string): number[] | null {
  const a = addr.split("%")[0];
  if (isIP(a) !== 6) return null;
  const tail = /(\d+)\.(\d+)\.(\d+)\.(\d+)$/.exec(a);
  const hex = tail ? `${a.slice(0, tail.index)}${((+tail[1] << 8) | +tail[2]).toString(16)}:${((+tail[3] << 8) | +tail[4]).toString(16)}` : a;
  const [head, rest] = hex.includes("::") ? hex.split("::") : [hex, undefined];
  const parse = (s: string | undefined) => (s ? s.split(":").map((g) => parseInt(g, 16)) : []);
  const left = parse(head);
  const right = parse(rest);
  const groups = rest === undefined ? left : [...left, ...Array<number>(8 - left.length - right.length).fill(0), ...right];
  return groups.length === 8 ? groups : null;
}

/**
 * The part of an address that identifies one client for rate limits and caps: an IPv4 address as is
 * (also when IPv4-mapped), an IPv6 address by its /64 (one subscriber usually holds a whole /64, so
 * per-address keys would hand them 2^64 buckets). Anything else (a placeholder peer) as is.
 */
export function addressKey(addr: string): string {
  const g = ipv6Groups(addr);
  if (!g) return addr;
  if (g.slice(0, 5).every((x) => x === 0) && g[5] === 0xffff) return `${g[6] >> 8}.${g[6] & 0xff}.${g[7] >> 8}.${g[7] & 0xff}`;
  return `${g.slice(0, 4).map((x) => x.toString(16)).join(":")}::/64`;
}

/**
 * Rate-limit / failure-count / pending-cap key: the client address (IPv6 grouped by /64) namespaced by
 * listener, so a forwarded address never shares a bucket with a local one.
 */
export const clientKey = (req: IncomingMessage, via: ListenerKind): string => `${via}:${addressKey(clientIp(req, via))}`;

/**
 * "https" when this server terminates TLS (TCP with --tls-cert), or the reverse proxy says so on the
 * proxy socket. X-Forwarded-Proto counts only there: any local user can reach the TCP port, so a
 * loopback TCP peer is not a proxy. Never "https" on the tunnel socket.
 */
export function requestProto(req: IncomingMessage, via: ListenerKind, tls: boolean): "http" | "https" {
  if (via === "tunnel") return "http";
  if (via === "tcp") return tls ? "https" : "http";
  const xfp = req.headers["x-forwarded-proto"];
  return typeof xfp === "string" && xfp.split(",")[0].trim().toLowerCase() === "https" ? "https" : "http";
}

/** Splits a Host header into hostname and optional port. Null when malformed. */
export function parseHost(header: string | undefined): { hostname: string; port: string } | null {
  if (!header) return null;
  const m = /^(\[[0-9a-fA-F:.]+\]|[A-Za-z0-9.-]+)(?::(\d{1,5}))?$/.exec(header.trim());
  return m ? { hostname: m[1].toLowerCase().replace(/\.$/, ""), port: m[2] ?? "" } : null;
}

export const LOOPBACK_HOSTS = ["localhost", "127.0.0.1", "[::1]"];

/**
 * DNS-rebinding guard: the Host header must name this server. Entries without a port match any port
 * (an SSH tunnel may forward to a different local port); entries with one match exactly.
 */
export function hostAllowed(header: string | undefined, allowlist: readonly string[]): boolean {
  const host = parseHost(header);
  if (!host) return false;
  return allowlist.some((entry) => {
    const e = parseHost(entry);
    return e !== null && e.hostname === host.hostname && (e.port === "" || e.port === host.port);
  });
}

export function parseCookies(header: string | undefined): Map<string, string> {
  const out = new Map<string, string>();
  for (const part of (header ?? "").split(";")) {
    const i = part.indexOf("=");
    if (i > 0) out.set(part.slice(0, i).trim(), part.slice(i + 1).trim());
  }
  return out;
}
