import { hostname } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { ADMIN_SOCKET_FILE, DEFAULT_LISTEN_HOST, DEFAULT_PORT } from "./config.ts";
import { parseHost } from "./http.ts";
import { isGroupSpec } from "./unix-socket.ts";

/** Command line and environment for `pandaos-relay`. Flags win over environment variables. */

export const DEFAULT_STATE_DIR = "/var/lib/pandaos-relay";
export const ADMIN_COMMANDS = [
  "pair", "approve", "approve-code", "enroll-host", "sign-in-host", "devices", "pending", "deny", "clear", "revoke", "delete-account", "rotate-connect-secret",
] as const;
/** Admin commands that take one argument (an id; for `sign-in-host`, the device as JSON). */
const WITH_ARG: Readonly<Record<string, string>> = {
  revoke: "device-id", deny: "request-id|device-id", approve: "request-id|device-id", "approve-code": "request-id|device-id", "sign-in-host": "device-json",
};
export type AdminCommandName = (typeof ADMIN_COMMANDS)[number];

export interface ServeOptions {
  readonly mode: "serve";
  readonly host: string;
  readonly port: number;
  readonly stateDir: string;
  readonly adminSocket: string;
  readonly publicHosts: string[];
  readonly name: string;
  readonly tlsCert?: string;
  readonly tlsKey?: string;
  /** SSH tunnel socket (codeless approval) and the group it is handed to. */
  readonly tunnelSocket?: string;
  readonly tunnelGroup?: string;
  /** Reverse-proxy socket (X-Forwarded-For trusted) and its group. */
  readonly proxySocket?: string;
  readonly proxyGroup?: string;
  /** The server's own PandaCode host's socket (relay attestation, no pairing) and its group. */
  readonly hostSocket?: string;
  readonly hostGroup?: string;
  /** Where to write the relay id at startup. */
  readonly idFile?: string;
  /** Where to write the connect secret at startup (0640, tunnel group): it makes tunnel pairing codeless. */
  readonly secretFile?: string;
}

export interface AdminOptions {
  readonly mode: "admin";
  readonly command: AdminCommandName;
  /** The id of `revoke` / `deny` / `approve` / `approve-code`; the device JSON of `sign-in-host`. */
  readonly id?: string;
  /** `approve --grant control|none`: whether root's approval binds a Control grant on the server's host (none by default). */
  readonly grant?: "control" | "none";
  readonly adminSocket: string;
  readonly json: boolean;
}

export type Options = ServeOptions | AdminOptions | { mode: "help" } | { mode: "version" };

export const USAGE = `Usage:
  pandaos-relay [serve] [options]           run the relay
  pandaos-relay approve <request-id|device-id> [--grant control|none]
                                            approve one waiting request (see \`pending\`) as root, no code; with
                                            --grant control, the server's own host gives the device Control once it
                                            signs in (the only way to bind a host grant: no approval page does)
  pandaos-relay approve-code <request-id|device-id>
                                            mint a pairing code bound to one waiting request (see \`pending\`): it
                                            approves only that request, on any page; prints the device it is for
  pandaos-relay pair                        mint an unbound pairing code (compatibility): it approves whichever
                                            request it is typed into, and only on the code page off the SSH tunnel
  pandaos-relay enroll-host                 mint a code for a headless host (POST /v1/auth/code)
  pandaos-relay sign-in-host <device-json>  sign this server's own host in over the admin socket, no code and no
                                            rate limit; device-json is {"id","name","platform","publicKey"};
                                            prints {"token","account"} as JSON
  pandaos-relay devices | pending           list devices / pairing requests waiting for approval
  pandaos-relay deny <request-id|device-id> deny a waiting pairing request (its slot frees at once)
  pandaos-relay clear                       deny every waiting pairing request
  pandaos-relay revoke <device-id>          remove a device and close its socket (4001)
  pandaos-relay delete-account              remove every device (device tokens cannot delete the account)
  pandaos-relay rotate-connect-secret       replace the connect secret and rewrite --secret-file; signs nobody out

Options (environment variable in brackets):
  --listen <host:port>     address to bind [PANDAOS_RELAY_LISTEN], default ${DEFAULT_LISTEN_HOST}:${DEFAULT_PORT}
  --state-dir <dir>        state directory, created 0700 [PANDAOS_RELAY_STATE_DIR], default ${DEFAULT_STATE_DIR}
  --admin-socket <path>    admin Unix socket, mode 0600 [PANDAOS_RELAY_ADMIN_SOCKET], default <state-dir>/${ADMIN_SOCKET_FILE}
  --public-host <name>     Host header to accept besides localhost, repeatable [PANDAOS_RELAY_PUBLIC_HOSTS, comma separated]
  --name <name>            relay name shown on the pairing page [PANDAOS_RELAY_NAME], default the hostname
  --tls-cert <file> --tls-key <file>   serve HTTPS directly [PANDAOS_RELAY_TLS_CERT, PANDAOS_RELAY_TLS_KEY]
  --tunnel-socket <path>   Unix socket (0660) for SSH tunnels [PANDAOS_RELAY_TUNNEL_SOCKET]
  --tunnel-group <group>   group that owns the tunnel socket (and the id and secret files) [PANDAOS_RELAY_TUNNEL_GROUP]
  --proxy-socket <path>    Unix socket (0660) for a reverse proxy; the only place X-Forwarded-For counts [PANDAOS_RELAY_PROXY_SOCKET]
  --proxy-group <group>    group that owns the proxy socket, e.g. caddy [PANDAOS_RELAY_PROXY_GROUP]
  --host-socket <path>     Unix socket (0660) for this server's own PandaCode host, e.g. /run/panda-relay/host.sock
                           [PANDAOS_RELAY_HOST_SOCKET]: no pairing there; the only place the host can check it
                           reaches this relay (POST /v1/relay/attest) before it applies SSH-approval grants
  --host-group <group>     group that owns the host socket (the PandaCode host's) [PANDAOS_RELAY_HOST_GROUP]
  --id-file <path>         write the relay id here at startup, mode 0640 [PANDAOS_RELAY_ID_FILE]
  --secret-file <path>     write the connect secret here at startup, mode 0640, tunnel group [PANDAOS_RELAY_SECRET_FILE].
                           A pairing started on the tunnel socket with this secret is approved there without a code;
                           without it every approval needs a code from \`pair\`.
  --json                   admin commands: print the raw JSON reply`;

const list = (v: string | undefined) => (v ?? "").split(",").map((s) => s.trim()).filter(Boolean);

function parseListen(v: string): { host: string; port: number } {
  const m = /^(.*):(\d{1,5})$/.exec(v);
  const host = m ? m[1] : v;
  const port = m ? Number(m[2]) : DEFAULT_PORT;
  if (!parseHost(host) || port < 0 || port > 65535) throw new Error(`--listen must be host:port, got ${JSON.stringify(v)}`);
  return { host: host.replace(/^\[(.*)\]$/, "$1"), port };
}

type SocketOptions = Pick<ServeOptions, "tunnelSocket" | "tunnelGroup" | "proxySocket" | "proxyGroup" | "hostSocket" | "hostGroup" | "idFile" | "secretFile">;

const nonEmpty = (v: string | undefined) => (v === undefined || v.trim() === "" ? undefined : v.trim());

function socketOptions(values: Record<string, unknown>, env: NodeJS.ProcessEnv): SocketOptions {
  const pick = (flag: string, envName: string) => nonEmpty(values[flag] as string | undefined) ?? nonEmpty(env[envName]);
  const tunnelSocket = pick("tunnel-socket", "PANDAOS_RELAY_TUNNEL_SOCKET");
  const tunnelGroup = pick("tunnel-group", "PANDAOS_RELAY_TUNNEL_GROUP");
  const proxySocket = pick("proxy-socket", "PANDAOS_RELAY_PROXY_SOCKET");
  const proxyGroup = pick("proxy-group", "PANDAOS_RELAY_PROXY_GROUP");
  const hostSocket = pick("host-socket", "PANDAOS_RELAY_HOST_SOCKET");
  const hostGroup = pick("host-group", "PANDAOS_RELAY_HOST_GROUP");
  const idFile = pick("id-file", "PANDAOS_RELAY_ID_FILE");
  const secretFile = pick("secret-file", "PANDAOS_RELAY_SECRET_FILE");
  if (secretFile && !tunnelSocket) throw new Error("--secret-file needs --tunnel-socket");
  if (secretFile && secretFile === idFile) throw new Error("--secret-file and --id-file must differ");
  if (tunnelGroup && !tunnelSocket) throw new Error("--tunnel-group needs --tunnel-socket");
  if (proxyGroup && !proxySocket) throw new Error("--proxy-group needs --proxy-socket");
  if (hostGroup && !hostSocket) throw new Error("--host-group needs --host-socket");
  for (const g of [tunnelGroup, proxyGroup, hostGroup]) {
    if (g !== undefined && !isGroupSpec(g)) throw new Error(`invalid group ${JSON.stringify(g)}`);
  }
  if (tunnelSocket && tunnelSocket === proxySocket) throw new Error("--tunnel-socket and --proxy-socket must differ");
  if (hostSocket && (hostSocket === tunnelSocket || hostSocket === proxySocket)) throw new Error("--host-socket must differ from the tunnel and proxy sockets");
  if (hostSocket && !hostSocket.startsWith("/")) throw new Error("--host-socket must be an absolute path");
  return { tunnelSocket, tunnelGroup, proxySocket, proxyGroup, hostSocket, hostGroup, idFile, secretFile };
}

export function parseOptions(argv: string[], env: NodeJS.ProcessEnv): Options {
  const { values, positionals } = parseArgs({
    args: argv,
    allowPositionals: true,
    options: {
      listen: { type: "string" },
      "state-dir": { type: "string" },
      "admin-socket": { type: "string" },
      "public-host": { type: "string", multiple: true },
      name: { type: "string" },
      "tls-cert": { type: "string" },
      "tls-key": { type: "string" },
      "tunnel-socket": { type: "string" },
      "tunnel-group": { type: "string" },
      "proxy-socket": { type: "string" },
      "proxy-group": { type: "string" },
      "host-socket": { type: "string" },
      "host-group": { type: "string" },
      "id-file": { type: "string" },
      "secret-file": { type: "string" },
      json: { type: "boolean" },
      grant: { type: "string" },
      help: { type: "boolean", short: "h" },
      version: { type: "boolean" },
    },
  });
  if (values.help) return { mode: "help" };
  if (values.version) return { mode: "version" };
  const stateDir = values["state-dir"] ?? env.PANDAOS_RELAY_STATE_DIR ?? DEFAULT_STATE_DIR;
  const adminSocket = values["admin-socket"] ?? env.PANDAOS_RELAY_ADMIN_SOCKET ?? join(stateDir, ADMIN_SOCKET_FILE);
  const [command = "serve", ...rest] = positionals;

  if ((ADMIN_COMMANDS as readonly string[]).includes(command)) {
    const arg = WITH_ARG[command];
    if (arg !== undefined && rest.length !== 1) throw new Error(`usage: pandaos-relay ${command} <${arg}>`);
    if (arg === undefined && rest.length > 0) throw new Error(`${command} takes no arguments`);
    if (values.grant !== undefined && command !== "approve") throw new Error("--grant only goes with approve");
    if (values.grant !== undefined && values.grant !== "control" && values.grant !== "none") throw new Error("--grant takes control or none");
    const grant = command === "approve" ? { grant: (values.grant ?? "none") as "control" | "none" } : {};
    return { mode: "admin", command: command as AdminCommandName, id: rest[0], adminSocket, json: !!values.json, ...grant };
  }
  if (command !== "serve" || rest.length > 0) throw new Error(`unknown command ${JSON.stringify(command)}\n\n${USAGE}`);

  const { host, port } = parseListen(values.listen ?? env.PANDAOS_RELAY_LISTEN ?? `${DEFAULT_LISTEN_HOST}:${DEFAULT_PORT}`);
  const publicHosts = [...(values["public-host"] ?? []).flatMap(list), ...list(env.PANDAOS_RELAY_PUBLIC_HOSTS)];
  const bad = publicHosts.find((h) => !parseHost(h));
  if (bad) throw new Error(`invalid public host ${JSON.stringify(bad)}`);
  const tlsCert = values["tls-cert"] ?? env.PANDAOS_RELAY_TLS_CERT;
  const tlsKey = values["tls-key"] ?? env.PANDAOS_RELAY_TLS_KEY;
  if (!!tlsCert !== !!tlsKey) throw new Error("--tls-cert and --tls-key go together");
  const name = (values.name ?? env.PANDAOS_RELAY_NAME ?? hostname()).trim();
  if (!name || name.length > 64 || /[\u0000-\u001f\u007f]/.test(name)) throw new Error("--name must be 1-64 printable characters");
  return { mode: "serve", host, port, stateDir, adminSocket, publicHosts, name, tlsCert, tlsKey, ...socketOptions(values, env) };
}
