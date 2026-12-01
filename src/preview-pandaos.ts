/** Browser preview for Settings → PandaOS: saved setups in memory and simulated probes, no network. Native builds
 * use src-tauri/src/pandaos.rs. Test hooks on `window`:
 * - `__pandaosSeedTargets(targets)` replaces the saved setups;
 * - `__pandaosSshProbe` / `__pandaosBoatProbe` override the next probe answers (partial objects);
 * - `__pandaosSshMissing = true` reports no ssh client; `__pandaosCalls` lists every command with its args;
 * - `__pandaosLoadError = 'message'` makes `pandaos_load` fail until it is cleared (then Retry loads).
 * The host `unreachable.test` (SSH or boat URL) always answers unreachable; SSH ports 80 and 443 answer like a web
 * server (reachable, no SSH greeting), as pandaos.rs reports it. */
import {
  ACCESS_REQUIRED_ERROR, BIDI_RE, BOAT_URL_ASCII_ERROR, BOAT_URL_CREDENTIALS_ERROR, DOMAIN_ERROR, DOMAIN_MAX, DOMAIN_RE, EMAIL_MAX, EMAIL_RE, NAME_MAX, URL_MAX,
  boatAuthorityError, boatUrlError, canonicalBoatUrl, isOsInstall, isPromptingStandardHarness, isValidHost, isValidIpv4, remoteDeviceIdError, trimRemoteDeviceId, trimSpaces,
} from './pandaos-core';
import type { PandaOsBoatProbe, PandaOsSshProbe, PandaOsWireInput, PandaOsWireSnapshot, PandaOsWireTarget } from './pandaos-core';
import type { Session } from './types';

const UNREACHABLE = 'unreachable.test';
const NOT_SSH_PORTS = new Set([80, 443]);
/** The fields pandaos.rs accepts (`deny_unknown_fields`): anything else, a key or password above all, is refused. */
const REQUIRED_STRINGS = ['name', 'mode', 'profile'];
const OPTIONAL_STRINGS = ['host', 'sshUser', 'installMethod', 'domain', 'acmeEmail', 'boatApiUrl', 'remoteDeviceId'];
const BOOLEANS = ['untrustedTenants', 'connectPandaCode', 'connectT3Code', 't3Direct', 'ownRelay'];
const STRING_LISTS = ['agentClis', 'checkedSteps'];
const FIELDS = new Set(['id', 'sshPort', ...REQUIRED_STRINGS, ...OPTIONAL_STRINGS, ...BOOLEANS, ...STRING_LISTS]);
const MODES = ['connect', 'install-remote', 'install-usb', 'boat-server'];
const PROFILES = ['headless', 'desktop', 'server'];
const INSTALL_METHODS = ['kexec', 'iso'];
const CLIS = ['claude-code', 'codex', 'gemini-cli', 'opencode'];
/** pandaos.rs limits (names, domains, emails and URLs shared with pandaos-core.ts). */
const MAX_TARGETS = 50, MAX_NAME = NAME_MAX, MAX_HOST = 253, MAX_DOMAIN = DOMAIN_MAX, MAX_USER = 32, MAX_EMAIL = EMAIL_MAX;
const MAX_URL = URL_MAX, MAX_ID = 64, MAX_STEPS = 32, MAX_STEP = 64;
/** Raw (pre-dedup) list caps: a huge array of repeats is refused before any per-item work. */
const MAX_CLIS_RAW = 16;
const SSH_CONNECT_TIMEOUT_SECS = 3;
const SSH_PROBE_ADDRESS_ERROR = 'The SSH probe refused an unsafe destination address (link-local, metadata, unspecified, broadcast or multicast).';
export const BOAT_PROBE_ADDRESS_ERROR = 'The boat probe refused an unsafe destination address. Plain HTTP requires loopback. HTTPS cannot use link-local, unspecified, broadcast or multicast addresses, or cloud metadata endpoints (IMDS).';
/** `is_target_id` in pandaos.rs: an ASCII letter or digit, then up to 63 letters, digits, `_` or `-`. */
const ID_RE = new RegExp(`^[A-Za-z0-9][A-Za-z0-9_-]{0,${MAX_ID - 1}}$`);
const MISSING = 'This PandaOS target no longer exists.';
const HOST_ERROR = 'Enter a host name, IPv4 or IPv6 address (letters, digits, dots and dashes; IPv6 may use [brackets]).';
const EMAIL_ERROR = 'Enter a valid email address for certificate notices.';
const BOAT_URL_ERROR = 'Enter the boat API address, such as https://boat.example.com.';
/** Rust's `char::is_control`: C0 and C1 control characters. */
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/;
let targets: PandaOsWireTarget[] = [];
let sequence = 0;

const copy = (target: PandaOsWireTarget): PandaOsWireTarget => ({ ...target, agentClis: [...target.agentClis], checkedSteps: [...target.checkedSteps] });
const snapshot = (): PandaOsWireSnapshot => ({ targets: targets.map(copy), sshInstalled: !(window as any).__pandaosSshMissing });
const delay = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));
const str = (value: unknown) => typeof value === 'string' ? value : '';
const chars = (value: string) => [...value].length;

/** `trimmed` in pandaos.rs: control characters are refused before trimming, so "box\n" never passes as "box", and only
 * ASCII spaces are trimmed (an edge NBSP, U+3000 or U+2028 stays and is refused by the field's own rule). */
function trimmed(raw: string, error: string): string {
  if (CONTROL.test(raw)) throw new Error(error);
  return trimSpaces(raw);
}
/** As pandaos.rs: control characters are refused and only ASCII spaces trimmed (never JS `trim()`), so `"connect\u00A0"`
 * and `"claude-code\r"` are refused here exactly as natively. */
const enumText = (value: string) => CONTROL.test(value) ? value : trimSpaces(value);
function oneOf(value: unknown, allowed: string[], what: string): string {
  const text = enumText(str(value));
  if (!allowed.includes(text)) throw new Error(`Choose a valid ${what}: ${allowed.join(', ')}.`);
  return text;
}
/** Same as `is_device_name` in pandaos.rs: every mode but boat-server names a device, which reaches shell commands. */
const DEVICE_NAME_RE = /^[A-Za-z0-9][A-Za-z0-9-]{0,59}$/;
function validateName(raw: string, mode: string): string {
  const labelError = `Give the target a name of up to ${MAX_NAME} characters, without quotes, < or >.`;
  // A boat server keeps a free-form label: no text-direction or invisible characters (Cf, Zs and the U+2060–U+206F
  // block), checked on the raw text BEFORE any trimming: JS trim() strips a BOM or NBSP that Rust's trim keeps and refuses.
  if (mode === 'boat-server' && BIDI_RE.test(raw)) throw new Error(labelError);
  const name = trimmed(raw, labelError);
  if (mode === 'boat-server') {
    // No markup or quote characters either.
    if (!name || chars(name) > MAX_NAME || /[<>"']/.test(name)) throw new Error(labelError);
  } else if (!DEVICE_NAME_RE.test(name)) {
    throw new Error(`Use a device name of up to ${MAX_NAME} letters, digits and dashes, starting with a letter or digit.`);
  }
  return name;
}
function validateHost(raw: string): string {
  const host = trimmed(raw, HOST_ERROR);
  if (!host) return '';
  // The wizard's strict rules: LDH host labels or IPv4, or IPv6 (bare or fully bracketed) with `::` and IPv4 tails.
  if (host.length > MAX_HOST || !isValidHost(host)) throw new Error(HOST_ERROR);
  return host;
}
function validateSshUser(raw: string): string {
  const user = trimmed(raw, 'Enter an SSH user without control characters.');
  if (!user) return '';
  if (user.length > MAX_USER || !/^[A-Za-z_][A-Za-z0-9_.-]*$/.test(user)) throw new Error(`Enter an SSH user of up to ${MAX_USER} letters, digits, dots, dashes or underscores, starting with a letter or underscore.`);
  return user;
}
function validatePort(value: unknown): number {
  // serde reads a u16: anything else is a decode error natively; 0 is refused by validate_port.
  const port = value === undefined ? 22 : value;
  if (typeof port !== 'number' || !Number.isInteger(port) || port < 0 || port > 65535) throw new Error('invalid value: expected u16');
  if (port === 0) throw new Error('Enter an SSH port between 1 and 65535.');
  return port;
}
function validateDomain(raw: string): string {
  const domain = trimmed(raw, DOMAIN_ERROR);
  if (!domain) return '';
  if (domain.length > MAX_DOMAIN || !DOMAIN_RE.test(domain)) throw new Error(DOMAIN_ERROR);
  return domain;
}
/** The ACME email is optional (an empty one is stored as ''); a non-empty one must be valid. */
function validateEmail(raw: string): string {
  const email = trimmed(raw, EMAIL_ERROR);
  if (!email) return '';
  // `[A-Za-z0-9._%+-]+` local part (never starting with `-`) and a lowercase domain, as the wizard and pandaos.rs check.
  if (email.length > MAX_EMAIL || email.startsWith('-') || !EMAIL_RE.test(email)) throw new Error(EMAIL_ERROR);
  return email;
}
const dedup = (items: string[]) => items.filter((item, index) => items.indexOf(item) === index);
function validateClis(raw: unknown): string[] {
  const list = Array.isArray(raw) ? raw : [];
  if (list.length > MAX_CLIS_RAW) throw new Error(`Choose up to ${MAX_CLIS_RAW} agent CLIs.`);
  const clis = dedup((list as string[]).map(enumText));
  const unknown = clis.find(cli => !CLIS.includes(cli));
  if (unknown !== undefined) throw new Error(`“${[...unknown].filter(c => !CONTROL.test(c)).slice(0, 40).join('')}” is not a supported agent CLI. Choose from ${CLIS.join(', ')}.`);
  return clis;
}
function validateSteps(raw: unknown): string[] {
  const list = Array.isArray(raw) ? raw : [];
  // Capped before dedup, so 10,000 repeats of one id are refused rather than collapsed.
  if (list.length > MAX_STEPS) throw new Error(`Track up to ${MAX_STEPS} checklist steps.`);
  const steps = dedup(list as string[]);
  if (steps.some(step => !step || step.length > MAX_STEP || !/^[a-z0-9_-]+$/.test(step))) throw new Error(`Checklist step ids use up to ${MAX_STEP} lowercase letters, digits, dashes or underscores.`);
  return steps;
}
const isLoopback = (url: URL) => ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname.toLowerCase());
function parseBoatUrl(input: string): URL {
  const raw = trimmed(input, 'The boat API address cannot contain control characters.');
  if (!raw || raw.length > MAX_URL || /\s/.test(raw)) throw new Error(BOAT_URL_ERROR);
  // Non-ASCII (look-alike homograph hosts such as `bоat` with a Cyrillic о) is refused before URL parsing punycodes it.
  if (/[^\x20-\x7e]/.test(raw)) throw new Error(BOAT_URL_ASCII_ERROR);
  // A literal `https://` (or `http://`) is required: `https:host` and `https:/host` parse as URLs too.
  if (/^https?:(?!\/\/)/i.test(raw)) throw new Error('The boat API address must start with https://.');
  // As pandaos.rs: a slash right after `://` (`https:///@evil.com`), any `@` (userinfo, even empty) and any `%`
  // (`exa%6dple.com`) before the first `/` are refused on the raw text, before URL normalises them away.
  const authority = boatAuthorityError(raw);
  if (authority === BOAT_URL_CREDENTIALS_ERROR) throw new Error('Remove the user name or password from the boat API address; keys are stored separately.');
  if (authority) throw new Error(BOAT_URL_ERROR);
  let url: URL;
  try { url = new URL(raw); } catch { throw new Error(BOAT_URL_ERROR); }
  if (canonicalBoatUrl(raw).length > MAX_URL) throw new Error(BOAT_URL_ERROR);
  // Shell symbols, userinfo, queries, fragments and non-LDH hosts (`a&reboot&b`, `a(b)`, `a*b`) are refused like the wizard.
  const strict = boatUrlError(raw);
  if (strict && !/^Use https:\/\//.test(strict)) throw new Error(strict);
  if (url.username || url.password) throw new Error('Remove the user name or password from the boat API address; keys are stored separately.');
  if (url.search || url.hash || /[?#]/.test(raw)) throw new Error('Remove query parameters or fragments from the boat API address; keys are stored separately.');
  if (!url.hostname) throw new Error('The boat API address needs a host.');
  if (url.protocol === 'https:') return url;
  if (url.protocol === 'http:') {
    if (isLoopback(url)) return url;
    throw new Error('Use https:// for the boat API; plain http:// is only allowed for this computer (localhost).');
  }
  throw new Error('The boat API address must start with https://.');
}
function validateBoatUrl(input: string): string {
  const raw = trimmed(input, 'The boat API address cannot contain control characters.');
  if (!raw) return '';
  parseBoatUrl(raw);
  // Stored canonically (parsed origin plus the raw path, no `/` added), like `toWire` in pandaos-core.ts.
  return canonicalBoatUrl(raw);
}

/** Decode wire types before applying the field rules, as serde does before `validated`. */
function checkWireInput(input: Record<string, unknown>, stored = false): void {
  const unknown = Object.keys(input).find(key => !FIELDS.has(key));
  if (unknown !== undefined) throw new Error(`unknown field \`${unknown}\``);
  for (const key of REQUIRED_STRINGS) {
    if (stored && key === 'name' && input.name === undefined) continue;
    if (typeof input[key] !== 'string') throw new Error(`${key}: expected a string`);
  }
  for (const key of OPTIONAL_STRINGS) {
    if (input[key] !== undefined && typeof input[key] !== 'string') throw new Error(`${key}: expected a string`);
  }
  for (const key of BOOLEANS) {
    if (input[key] !== undefined && typeof input[key] !== 'boolean') throw new Error(`${key}: expected a boolean`);
  }
  for (const key of STRING_LISTS) {
    const list = input[key];
    if (list !== undefined && (!Array.isArray(list) || Array.from(list).some(value => typeof value !== 'string'))) {
      throw new Error(`${key}: expected an array of strings`);
    }
  }
  const id = input.id;
  if (id != null && typeof id !== 'string') throw new Error('id: expected a string');
  const port = input.sshPort;
  if (port !== undefined && (typeof port !== 'number' || !Number.isInteger(port) || port < 0 || port > 65535)) {
    throw new Error('invalid value: expected u16');
  }
}

/** Mirrors `validated` in pandaos_validate.rs field by field. */
function clean(input: Record<string, unknown>, id: string, createdAt: number, updatedAt: number): PandaOsWireTarget {
  const connectT3Code = input.connectT3Code === true, t3Direct = input.t3Direct === true;
  if (connectT3Code && t3Direct) throw new Error('Choose either T3 Code Connect or Direct T3 Code, not both.');
  // pandaos.rs validates the mode first: the name rule depends on it.
  const mode = oneOf(input.mode, MODES, 'mode') as PandaOsWireInput['mode'];
  const target: PandaOsWireTarget = {
    id,
    name: validateName(str(input.name), mode),
    mode,
    profile: oneOf(input.profile, PROFILES, 'profile') as PandaOsWireInput['profile'],
    host: validateHost(str(input.host)),
    sshUser: validateSshUser(str(input.sshUser)),
    sshPort: validatePort(input.sshPort),
    installMethod: oneOf(input.installMethod === undefined ? 'kexec' : input.installMethod, INSTALL_METHODS, 'install method') as PandaOsWireInput['installMethod'],
    domain: validateDomain(str(input.domain)),
    acmeEmail: validateEmail(str(input.acmeEmail)),
    untrustedTenants: input.untrustedTenants === true,
    connectPandaCode: input.connectPandaCode === true,
    connectT3Code, t3Direct,
    ownRelay: input.ownRelay === true,
    agentClis: validateClis(input.agentClis) as PandaOsWireInput['agentClis'],
    boatApiUrl: validateBoatUrl(str(input.boatApiUrl)),
    remoteDeviceId: trimRemoteDeviceId(str(input.remoteDeviceId)),
    checkedSteps: validateSteps(input.checkedSteps),
    createdAt, updatedAt,
  };
  const idError = remoteDeviceIdError(target.remoteDeviceId);
  if (idError) throw new Error(idError);
  crossCheck(target);
  return target;
}

/** The cross-field rules (after every field passed on its own), as the wizard's `validateTarget` and `toWire` see them:
 * SSH details where the setup uses SSH, a boat URL for a boat server, a domain for a server install, and a way to reach
 * every box except a server install (a server in connect mode may use agent CLIs instead). */
function crossCheck(target: PandaOsWireTarget): void {
  const boat = target.mode === 'boat-server', install = target.mode === 'install-remote' || target.mode === 'install-usb';
  const sshRequired = (target.mode === 'install-remote' && target.installMethod === 'kexec') || (target.mode === 'connect' && target.t3Direct);
  const usesSsh = target.mode === 'install-remote' || (target.mode === 'install-usb' && target.t3Direct);
  if (sshRequired && !target.host) throw new Error('Enter the SSH host for this setup.');
  if ((sshRequired || (usesSsh && target.host)) && !target.sshUser) throw new Error('Enter the SSH user for this setup.');
  if (boat && !target.boatApiUrl) throw new Error(BOAT_URL_ERROR);
  if (install && target.profile === 'server' && !target.domain) throw new Error('Enter the domain for this server install.');
  const access = target.connectPandaCode || target.connectT3Code || target.t3Direct || target.ownRelay;
  // A server install needs no access method; connecting an existing server still needs a way in or an agent CLI.
  const exempt = target.profile === 'server' && (install || target.agentClis.length > 0);
  if (!boat && !access && !exempt) throw new Error(ACCESS_REQUIRED_ERROR);
}

/** `upsert` in pandaos.rs: updates keep their place, new targets are appended, at most 50. */
function saveTarget(input: unknown): { snapshot: PandaOsWireSnapshot; saved: PandaOsWireTarget } {
  if (!input || typeof input !== 'object' || Array.isArray(input)) throw new Error('Missing setup.');
  const raw = input as Record<string, unknown>;
  checkWireInput(raw);
  const wanted = typeof raw.id === 'string' ? raw.id.trim() : '';
  if (wanted && !ID_RE.test(wanted)) throw new Error('This PandaOS target id is not valid.');
  const existing = wanted ? targets.find(target => target.id === wanted) : undefined;
  if (wanted && !existing) throw new Error(MISSING);
  if (!existing && targets.length >= MAX_TARGETS) throw new Error(`Use up to ${MAX_TARGETS} PandaOS targets.`);
  const now = Math.min(Date.now(), Number.MAX_SAFE_INTEGER);
  const updatedAt = existing ? Math.min(Number.MAX_SAFE_INTEGER, Math.max(now, existing.updatedAt + 1)) : now;
  const saved = clean(raw, existing?.id ?? nextId(), existing?.createdAt ?? now, updatedAt);
  targets = existing ? targets.map(target => target.id === saved.id ? saved : target) : [...targets, saved];
  return { snapshot: snapshot(), saved: copy(saved) };
}

function nextId(used = new Set(targets.map(target => target.id))): string {
  let id: string;
  do { id = `pandaos-${++sequence}`; } while (used.has(id));
  return id;
}

function seedTimestamp(value: unknown, fallback: number): number {
  // Seed fixtures may omit timestamps, but supplied timestamps must meet the stored Target wire rules.
  if (value === undefined) return fallback;
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0) throw new Error('Timestamp is out of range.');
  return value;
}

function unsafeIpv4(first: number, second: number, tail: number): boolean {
  return (first === 0 && second === 0 && tail === 0)
    || (first === 169 && second === 254)
    || (first === 255 && second === 255 && tail === 0xffff)
    || (first >= 224 && first <= 239);
}

/** A validated host's literal-address policy. URL canonicalizes IPv6 spelling without resolving DNS. */
export function unsafeProbeLiteral(host: string): boolean {
  if (isValidIpv4(host)) {
    const [a, b, c, d] = host.split('.').map(Number);
    return unsafeIpv4(a, b, c * 256 + d);
  }
  if (!host.includes(':')) return false;
  const bracketed = host.startsWith('[') ? host : `[${host}]`;
  const ip = new URL(`https://${bracketed}`).hostname.slice(1, -1);
  if (ip.startsWith('::ffff:')) {
    const [high, low] = ip.slice(7).split(':').map(part => parseInt(part, 16));
    return unsafeIpv4(high >> 8, high & 0xff, low);
  }
  const first = parseInt(ip.split(':', 1)[0], 16);
  return ip === '::' || ip === 'fd00:ec2::254'
    || (first & 0xffc0) === 0xfe80 || (first & 0xff00) === 0xff00;
}

async function probeSsh(host: string, port: number): Promise<PandaOsSshProbe> {
  const name = validateHost(typeof host === 'string' ? host : '');
  if (!name) throw new Error('Enter the host to check.');
  validatePort(port);
  await delay(180);
  const w = window as any, sshInstalled = !w.__pandaosSshMissing;
  if (unsafeProbeLiteral(name)) return { reachable: false, latencyMs: null, banner: null, sshInstalled, error: SSH_PROBE_ADDRESS_ERROR };
  const base: PandaOsSshProbe = name === UNREACHABLE
    ? { reachable: false, latencyMs: null, banner: null, sshInstalled, error: `${name}:${port} did not answer within ${SSH_CONNECT_TIMEOUT_SECS} seconds.` }
    : NOT_SSH_PORTS.has(port)
      ? { reachable: true, latencyMs: 18, banner: null, sshInstalled, error: 'The port answered, but not with an SSH greeting.' }
      : { reachable: true, latencyMs: 18, banner: 'SSH-2.0-OpenSSH_9.9', sshInstalled, error: null };
  return { ...base, ...(w.__pandaosSshProbe ?? {}) };
}

async function probeBoat(apiUrl: string): Promise<PandaOsBoatProbe> {
  const url = parseBoatUrl(typeof apiUrl === 'string' ? apiUrl : '');
  await delay(180);
  const healthUrl = `${url.origin}/healthz`;
  if (unsafeProbeLiteral(url.hostname)) {
    return { reachable: false, statusCode: null, latencyMs: null, healthUrl, error: BOAT_PROBE_ADDRESS_ERROR };
  }
  const base: PandaOsBoatProbe = url.hostname === UNREACHABLE || url.hostname.endsWith(`.${UNREACHABLE}`)
    ? { reachable: false, statusCode: null, latencyMs: null, healthUrl, error: 'Could not reach the boat API. Check the address and your network.' }
    : { reachable: true, statusCode: 200, latencyMs: 42, healthUrl, error: null };
  return { ...base, ...((window as any).__pandaosBoatProbe ?? {}) };
}

export function installPandaOsHooks(): void {
  const w = window as any;
  /** Seeds wire-shaped targets (as pandaos.rs stores them); missing fields take the native defaults. */
  w.__pandaosSeedTargets = (seed: Record<string, unknown>[]) => {
    if (!Array.isArray(seed) || seed.length > MAX_TARGETS) throw new Error(`Use up to ${MAX_TARGETS} PandaOS targets.`);
    const used = new Set(seed.flatMap(item => typeof item?.id === 'string' ? [item.id] : []));
    const seen = new Set<string>();
    targets = seed.map(item => {
      if (!item || typeof item !== 'object' || Array.isArray(item)) throw new Error('Missing setup.');
      const { id, createdAt, updatedAt, ...rest } = item;
      if (id !== undefined && (typeof id !== 'string' || !ID_RE.test(id))) throw new Error('This PandaOS target id is not valid.');
      checkWireInput(rest, true);
      const created = seedTimestamp(createdAt, Date.now());
      const targetId = id ?? nextId(used);
      if (seen.has(targetId)) throw new Error('The PandaOS targets file repeats a target id.');
      seen.add(targetId);
      return clean(rest, targetId, created, seedTimestamp(updatedAt, created));
    });
    return snapshot();
  };
}

const installChats = new Set<string>();
export function requirePreviewInstallHarness(provider: string): void {
  if (!isPromptingStandardHarness(provider)) {
    throw new Error('Choose a harness whose standard mode prompts for approval before installing PandaOS.');
  }
}
export const isPreviewInstallChat = (id: string) => installChats.has(id);
type CreateChat = (args: { provider: string; model: string }, install: boolean) => Promise<Session>;

async function createInstallChat(args: Record<string, any>, createChat: CreateChat): Promise<Session> {
  if (!isOsInstall(args.operation)) throw new Error('Choose a PandaOS OS-install operation.');
  if (typeof args.host !== 'string') throw new Error('Enter the PandaOS install host.');
  if (typeof args.provider !== 'string' || typeof args.model !== 'string' || args.model.length > 200) throw new Error('Invalid harness or model.');
  requirePreviewInstallHarness(args.provider);
  const title = typeof args.title === 'string' ? args.title.trim() : '';
  if (title.length > 200) throw new Error('Title must be 1–200 characters.');
  const task = await createChat({ provider: args.provider, model: args.model }, true);
  if (title) task.title = title;
  installChats.add(task.id);
  return task;
}

export async function invokePandaOs<T>(command: string, args: Record<string, any>, createChat?: CreateChat): Promise<T> {
  installPandaOsHooks();
  ((window as any).__pandaosCalls ??= []).push({ command, args });
  switch (command) {
    case 'pandaos_load': {
      // `__pandaosLoadError` (a message) makes loading fail until it is cleared, so tests can exercise Retry.
      const failure = (window as any).__pandaosLoadError;
      if (failure) throw new Error(String(failure));
      return snapshot() as T;
    }
    case 'pandaos_create_install_chat': {
      if (!createChat) throw new Error('Preview chat creation is unavailable.');
      return await createInstallChat(args, createChat) as T;
    }
    case 'pandaos_save_target': return saveTarget(args.target) as T;
    case 'pandaos_delete_target': {
      if (!targets.some(target => target.id === args.id)) throw new Error(MISSING);
      targets = targets.filter(target => target.id !== args.id);
      return snapshot() as T;
    }
    case 'pandaos_probe_ssh': return await probeSsh(args.host, args.port) as T;
    case 'pandaos_probe_boat': return await probeBoat(args.apiUrl) as T;
    default: throw new Error(`Unknown PandaOS command: ${command}`);
  }
}
