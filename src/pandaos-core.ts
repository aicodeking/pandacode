/* PandaOS setup core (Settings → Connections → PandaOS). Pure, DOM-free and markup-free: types, constants,
 * defaults, validation and the wire record the native side stores in `pandaos.json` (no secrets). The view-state
 * selectors (pandaos-selectors.ts), the walkthrough (pandaos-walkthrough.ts) and the view markup (pandaos-markup.ts)
 * build on this module; it imports none of them. */
import type { ProviderId } from './types';

export type PandaOsMode = 'connect' | 'install-remote' | 'install-usb' | 'boat-server';
export type PandaOsProfile = 'headless' | 'desktop' | 'server';
export type PandaOsInstallMethod = 'kexec' | 'iso';
export type PandaOsAgentCli = 'claude-code' | 'codex' | 'gemini-cli' | 'opencode';
export type PandaOsTrustMode = 'trusted' | 'multi-tenant';
export type PandaOsHostOs = 'macos' | 'linux' | 'windows';
/** Who runs a step: the PandaOS box, this computer, a private terminal no agent sees, or the DNS provider. */
export type PandaOsAudience = 'box' | 'local' | 'private' | 'dns';
export type PandaOsWizardStep = 'choose' | 'configure' | 'walkthrough' | 'launch';
export type PandaOsPhase = 'Prepare' | 'Install PandaOS' | 'Configure server' | 'Connect';

export interface PandaOsTargetInput {
  id?: string;
  label: string;
  mode: PandaOsMode;
  profile: PandaOsProfile;
  deviceName: string;
  remoteDeviceId: string;
  sshHost: string;
  sshUser: string;
  sshPort: number;
  installMethod: PandaOsInstallMethod;
  pandaConnect: boolean;
  t3Connect: boolean;
  t3Direct: boolean;
  /** The server runs its own PandaCode relay (`services.pandacode-host.relay = "self"`); only honoured when
   * `ownRelayReady` (the pinned PandaOS ships it). */
  ownRelay: boolean;
  agentClis: PandaOsAgentCli[];
  domain: string;
  acmeEmail: string;
  trustMode: PandaOsTrustMode;
  boatApiUrl: string;
  /** Walkthrough steps the user ticked by hand. */
  checkedSteps: string[];
}
export interface PandaOsTarget extends PandaOsTargetInput { id: string; createdAt: number; updatedAt: number }
export interface PandaOsSnapshot { targets: PandaOsTarget[]; sshInstalled: boolean }
/** The shape `src-tauri/src/pandaos.rs` stores and returns (camelCase serde, unknown fields refused). One `name`
 * carries the device name of a box, or the label of a boat server. */
export interface PandaOsWireInput {
  id?: string;
  name: string;
  remoteDeviceId: string;
  mode: PandaOsMode;
  profile: PandaOsProfile;
  host: string;
  sshUser: string;
  sshPort: number;
  installMethod: PandaOsInstallMethod;
  domain: string;
  acmeEmail: string;
  untrustedTenants: boolean;
  connectPandaCode: boolean;
  connectT3Code: boolean;
  t3Direct: boolean;
  /** pandaos.rs `own_relay` (serde default false). */
  ownRelay: boolean;
  agentClis: PandaOsAgentCli[];
  boatApiUrl: string;
  checkedSteps: string[];
}
export interface PandaOsWireTarget extends PandaOsWireInput { id: string; createdAt: number; updatedAt: number }
export interface PandaOsWireSnapshot { targets: PandaOsWireTarget[]; sshInstalled: boolean }
export interface PandaOsSshProbe {
  reachable: boolean; latencyMs: number | null; banner: string | null; sshInstalled: boolean; error: string | null;
}
export interface PandaOsBoatProbe {
  reachable: boolean; statusCode: number | null; latencyMs: number | null; healthUrl: string; error: string | null;
}
export interface PandaOsCommandBlock {
  /** Stable id: a checked step stays checked when the commands are rebuilt. */
  id: string;
  title: string;
  detail: string;
  audience: PandaOsAudience;
  /** Empty when the step happens in PandaCode itself (sign in, connect boat, launch the agent). */
  command: string;
  language: 'sh' | 'powershell' | 'text' | 'nix';
  /** A step PandaCode can prove from live state. */
  detects?: 'remote-signed-in' | 'device-online' | 'boat-connected';
  /** The walkthrough section the step belongs to; `buildSetupCommands` always fills it in. */
  phase?: PandaOsPhase;
}
export interface PandaOsChecklistItem { id: string; title: string; audience: PandaOsAudience; done: boolean; detected: boolean }
export interface PandaOsLiveContext { remoteSignedIn: boolean; matchedDeviceOnline: boolean; boatConnected: boolean }

/* ---------- Constants ---------- */

/** The PandaOS release the walkthrough and prompts are pinned to. */
export const PANDAOS_VERSION = 'v0.2.0';
export const PANDAOS_REPO = 'AICodeKing/pandaos';
/** The commit the `v0.2.0` release tag points at. Runbooks and flakes are pinned to commits, never to a branch. */
export const PANDAOS_V0_2_0_SHA = '3756311ed30253e1b6a461bbedcc6e580317610a';
/** A pinned post-v0.2.0 commit that includes T3 Code Connect and Direct T3 Code (`t3-connect`, introduced in c16c8dd);
 * v0.2.0 predates it. */
export const PANDAOS_T3_SHA = '50bf8e0fdf8743b1e1c099e40506b86b0c71ba2f';
/** Every PandaOS revision the wizard pins, oldest first. Moving a pin appends the new commit here. */
export const PANDAOS_PIN_HISTORY: readonly string[] = [PANDAOS_V0_2_0_SHA, PANDAOS_T3_SHA];
/** The first PandaOS revision that ships components/pandacode-host/relay.nix (`services.pandacode-host.relay = "self"`)
 * with a PandaCode package on the server whose `pandacode serve` supports `--device-json` and `--relay-token-file` (the
 * relay's host enrollment uses both). null: no such PandaOS revision is pinned yet. Set it to that commit (and
 * list it in PANDAOS_PIN_HISTORY); the own-relay card then turns on for every setup pinned to it or a later revision. */
export const OWN_RELAY_MIN_PANDAOS: string | null = null;

/** Configure Access: T3 Code needs PandaOS newer than v0.2.0 (no commit ids in user-facing copy). */
export const T3_ACCESS_NOTE = 'Requires PandaOS with T3 Code (newer than v0.2.0; walkthrough includes the update step)';
export const DEFAULT_SSH_PORT = 22;
/** pandaos.rs limits: a target's name, a host or domain, an email and a URL. */
export const NAME_MAX = 60;
export const DOMAIN_MAX = 253;
export const EMAIL_MAX = 254;
export const URL_MAX = 2048;

interface ModeInfo { id: PandaOsMode; title: string; short: string; description: string; icon: string; chips: string[] }
export const MODES: ModeInfo[] = [
  {
    id: 'connect', short: 'Connect', title: 'Connect an existing PandaOS box', icon: 'monitor',
    description: 'Pair a box that already runs PandaOS with PandaCode or T3 Code.', chips: ['Behind NAT', 'No ports opened'],
  },
  {
    id: 'install-remote', short: 'Remote install', title: 'Install on a remote server with an agent', icon: 'server',
    description: 'An agent installs PandaOS over SSH and asks before every disk write.', chips: ['Agent-assisted', 'SSH + kexec'],
  },
  {
    id: 'install-usb', short: 'USB install', title: 'Install on a local PC or mini-PC (USB)', icon: 'download',
    description: 'Download, verify and flash the ISO, then boot and pair it.', chips: ['USB ISO', 'Offline install'],
  },
  {
    id: 'boat-server', short: 'boat server', title: 'Connect a PandaOS boat microVM server', icon: 'globe',
    description: 'Point PandaCode at a self-hosted boat API to run agents in microVMs.', chips: ['MicroVMs', 'HTTPS API'],
  },
];
interface ProfileInfo { id: PandaOsProfile; title: string; description: string; badges: string[] }
export const PROFILES: ProfileInfo[] = [
  {
    id: 'headless', title: 'Headless agent box', badges: ['~113 MB RAM', 'Console'],
    description: 'Console-only NixOS box with PandaCode Connect, /mem and checkpoints (add T3 Code via update).',
  },
  {
    id: 'desktop', title: 'Desktop + Computer Use', badges: ['~176 MB RAM', 'Wayland GUI'],
    description: 'Lightweight Wayland desktop (labwc, waybar, panda-menu) for computer use.',
  },
  {
    id: 'server', title: 'Self-hosted boat server', badges: ['Firecracker VMs', 'Needs KVM'],
    description: 'Firecracker microVM server with HTTPS API, gateway, SSH jump host and dashboard.',
  },
];
export const AGENT_CLIS: { id: PandaOsAgentCli; label: string; launch: string }[] = [
  { id: 'claude-code', label: 'Claude Code', launch: 'claude' },
  { id: 'codex', label: 'Codex', launch: 'codex' },
  { id: 'gemini-cli', label: 'Gemini CLI', launch: 'gemini' },
  { id: 'opencode', label: 'OpenCode', launch: 'opencode' },
];
export const AUDIENCE_LABELS: Record<PandaOsAudience, string> = {
  box: 'Your PandaOS box', local: 'This computer', private: 'Private terminal', dns: 'DNS provider',
};
export const modeInfo = (mode: PandaOsMode): ModeInfo => MODES.find(item => item.id === mode)!;
export const profileInfo = (profile: PandaOsProfile): ProfileInfo => PROFILES.find(item => item.id === profile)!;

const MODE_IDS = new Set<string>(MODES.map(mode => mode.id));
const PROFILE_IDS = new Set<string>(PROFILES.map(profile => profile.id));
const CLI_IDS = new Set<string>(AGENT_CLIS.map(cli => cli.id));

/* ---------- Wizard constants (no markup) ---------- */

export type LaunchMode = 'ask' | 'auto' | 'full';
export type AccessKey = 'pandaConnect' | 't3Connect' | 't3Direct' | 'ownRelay';
/** An action waiting on "Discard unsaved changes?"; `back` is the focus key of the button that asked. */
export type PendingDiscard = ({ kind: 'fresh' } | { kind: 'open'; id: string } | { kind: 'launch'; id: string }) & { back: string };
export type Probe<T> = { running: boolean; result?: T; error?: string };
/** Harness cards shown before "Show all": keeps Approvals and Launch above the fold. */
export const HARNESS_PREVIEW = 8;
export const LOCKED_HINT = 'Pick a setup type first to continue.';
export const OS_INSTALL_MODE_DISABLED = 'Disabled for OS installs so you approve the exact target disk before wiping.';
export const REMOTE_DEVICE_ID_CMD = "sudo awk -F'\"' '$2 == \"deviceId\" { print $4; exit }' /var/lib/agent/.local/share/ai.pandacode.desktop/remote.json";
export const PANDAOS_INSTALL_TEAM_LOCKED = 'PandaOS OS-install chats cannot use Agent Teams or background full-access workers so every disk-writing command stays behind Ask first approval.';
export const PANDAOS_INSTALL_MODE_LOCKED = 'PandaOS OS-install chats stay locked in Ask first mode so every disk-writing command requires your approval.';
export const OS_INSTALL_HARNESS_REQUIRED = 'OS installs require a harness that prompts before commands. Choose a prompting harness or copy the prompt below.';
export const NO_SAFE_MODE = 'This harness offers neither Ask first nor Auto, so Launch stays off. Pick another harness.';
export const STEPS = [
  { id: 'choose', label: 'Choose setup' },
  { id: 'configure', label: 'Configure' },
  { id: 'walkthrough', label: 'Walkthrough' },
  { id: 'launch', label: 'Launch agent' },
] as const;
/** `note` is the fallback while no harness is picked; a chosen harness shows its own policy (`launchModeNote`). */
export const LAUNCH_MODES: { id: LaunchMode; label: string; note: string }[] = [
  { id: 'ask', label: 'Ask first', note: 'Recommended. The harness’s Standard rules apply; PandaCode shows every approval request it raises.' },
  { id: 'auto', label: 'Auto', note: 'Edits and safe commands run; riskier actions still ask.' },
  {
    id: 'full', label: 'Full access',
    note: 'No approval prompts. The disk and secret gates in the instructions still apply, but nothing stops a mistaken command.',
  },
];
export const MODE_PREVIEW: Record<PandaOsMode, string[]> = {
  'connect': [
    'Signs the box in to PandaCode Connect, T3 Code or both', 'Installs the agent CLIs you pick',
    'Shows the box here the moment it comes online',
  ],
  'install-remote': [
    'Checks SSH, x86_64, UEFI and KVM before anything else', 'Boots the NixOS installer and asks before every disk write',
    'Installs your profile, then connects it',
  ],
  'install-usb': [
    'Downloads the v0.2.0 ISO and verifies its checksum and provenance', 'Flashes the stick with your OS’s own tools',
    'Pairs the box on first boot',
  ],
  'boat-server': [
    'Checks the server’s /healthz', 'Saves the API key to PandaCode’s secret store', 'Lets agents run in Firecracker microVMs',
  ],
};
export const ACCESS = [
  { key: 'pandaConnect', title: 'PandaCode Connect', note: 'Recommended · reach it from PandaCode anywhere, end-to-end encrypted', icon: 'globe' },
  // Short subtitles keep the three cards one height; the walkthrough adds the T3 update step when the box needs it.
  { key: 't3Connect', title: 'T3 Code Connect', note: 'Use from T3 Code apps via relay · includes the update step', icon: 'phone' },
  { key: 't3Direct', title: 'Direct T3 Code', note: 'No relay: SSH tunnel to port 3773 · includes the update step', icon: 'terminal' },
  { key: 'ownRelay', title: 'Server’s own relay', note: 'No GitHub: connect over SSH and approve in the browser', icon: 'server' },
] as const;
export const SAFETY: Record<LaunchMode, { tone: string; icon: string; text: string }> = {
  ask: { tone: 'success', icon: 'shield', text: 'Uses the harness’s Standard approval rules · Prompt keeps secrets out of chat' },
  auto: { tone: 'info', icon: 'shield', text: 'Riskier actions still ask · Prompt keeps secrets out of chat' },
  full: { tone: 'warn', icon: 'alert', text: 'Full access: no approval prompts · Prompt safety gates only' },
};
/** Every harness's Standard ('ask') policy, one entry per provider `approvalModes()` in approval-modes.ts knows,
 * classified from its Standard description there: `prompts` when Standard asks before commands and edits, else
 * `unprompted`. Keep it 1-to-1 with approval-modes.ts (a test asserts both lists match): a harness added there must be
 * classified here, and a harness missing here fails closed. */
export const STANDARD_POLICY = {
  // Claude Code family: "Use the harness’s normal rules. Ask you when approval is needed." (Claude Code's default mode).
  claude: 'prompts', glm: 'prompts', mimo: 'prompts', alibaba: 'prompts',
  grok: 'prompts', // "Grok asks before edits and commands, whatever its own config says."
  pi: 'prompts', omp: 'prompts', // "PandaCode asks before edits, commands and other non-read tools."
  cline: 'prompts', kilo: 'prompts', // "PandaCode asks before edits, commands and other tools."
  hermes: 'prompts', // "Asks you before terminal commands or dangerous actions."
  vibe: 'prompts', // "asks before tool executions."
  antigravity: 'prompts', // "asks you before edits, commands and other actions that need permission."
  'github-copilot': 'prompts', // "Allow All off. PandaCode asks before permission requests."
  codex: 'unprompted', // works in the project; asks only when an action needs extra permission.
  cursor: 'unprompted', // edits apply; only commands outside the Cursor allowlist ask.
  devin: 'unprompted', // edits apply; only commands it does not judge safe ask.
  deepseek: 'unprompted', // edits and runs commands inside the project freely.
  muse: 'unprompted', // its own reviewer may approve low-risk actions.
  zcode: 'unprompted', // asks only "when an action needs permission".
  // Newer ACP harnesses: their Standard text promises prompts, but none is yet verified to prompt before an OS-level
  // PandaOS run, so they launch one only behind the warning (and the Rust install lock in pandaos.rs refuses them).
  goose: 'unprompted', qwen: 'unprompted', letta: 'unprompted', fx: 'unprompted',
  // Local Models asks before edits and commands, but is not yet verified to prompt before a PandaOS install.
  local: 'unprompted',
  kimi: 'unprompted', opencode: 'unprompted', commandcode: 'unprompted', // the generic "normal rules" text, server-defined.
} as const satisfies Partial<Record<ProviderId, 'prompts' | 'unprompted'>>;
/** Harnesses whose Standard mode prompts before commands and edits, derived from STANDARD_POLICY. An allowlist, so it
 * fails closed: only these harnesses can launch an OS install directly. */
export const PROMPTING_STANDARD_HARNESSES: ReadonlySet<ProviderId> = new Set<ProviderId>(
  (Object.keys(STANDARD_POLICY) as (keyof typeof STANDARD_POLICY)[]).filter(id => STANDARD_POLICY[id] === 'prompts'),
);
export const isPromptingStandardHarness = (id: ProviderId | string): boolean => PROMPTING_STANDARD_HARNESSES.has(id as ProviderId);
export const DISK_ERASE_ADVICE = 'For disk-erasing installs, use Review in chat or a harness that prompts before every command.';
export interface HarnessRef { id: ProviderId; name: string }

/** PandaCode's one global boat connection: the inline Disconnect and Replace questions (actions and markup share them). */
export const DISCONNECT_QUESTION = 'Disconnect boat for all tasks?';
export const replaceQuestion = (from: string | null, to: string) =>
  `Replace connection to ${from ?? 'another boat server'} with ${to || 'this server'}?`;

export const plural = (count: number, word: string) => `${count} ${word}${count === 1 ? '' : 's'}`;
export const sameName = (a: string, b: string) => a.trim().toLowerCase() === b.trim().toLowerCase();
export const isOsInstall = (mode: PandaOsMode) => mode === 'install-remote' || mode === 'install-usb';
/** The SSH login of the running PandaOS box. A remote install's SSH fields are the installer's (rescue system's) root
 * login; the installed box takes panda@host:22. Other setups keep their own user (panda when empty) and port. */
export const boxLogin = (target: Pick<PandaOsTargetInput, 'mode' | 'sshUser' | 'sshPort'>): { user: string; port: number } =>
  target.mode === 'install-remote' ? { user: 'panda', port: 22 } : { user: target.sshUser.trim() || 'panda', port: target.sshPort };

/* ---------- Defaults ---------- */

export function defaultTarget(mode: PandaOsMode = 'connect'): PandaOsTargetInput {
  return {
    label: '', mode, profile: mode === 'install-remote' || mode === 'boat-server' ? 'server' : 'headless',
    // PandaOS boxes (existing or USB-installed) take SSH as panda (installed PandaOS refuses root logins); only the
    // remote installer starts as root on the provider OS.
    deviceName: 'pandaos', remoteDeviceId: '', sshHost: '', sshUser: mode === 'install-remote' ? 'root' : 'panda', sshPort: DEFAULT_SSH_PORT,
    installMethod: 'kexec', pandaConnect: mode !== 'boat-server', t3Connect: false, t3Direct: false, ownRelay: false,
    agentClis: mode === 'boat-server' ? [] : ['claude-code'],
    domain: '', acmeEmail: '', trustMode: 'trusted', boatApiUrl: '', checkedSteps: [],
  };
}

/** A saved or partial target from native storage, with every field present and typed. */
export function normalizeTarget(input: Partial<PandaOsTargetInput> | Record<string, unknown>): PandaOsTargetInput {
  const raw = (input ?? {}) as Record<string, unknown>;
  const mode = MODE_IDS.has(String(raw.mode)) ? raw.mode as PandaOsMode : 'connect';
  const base = defaultTarget(mode);
  const text = (value: unknown, fallback: string) => typeof value === 'string' ? value : fallback;
  const flag = (value: unknown, fallback: boolean) => typeof value === 'boolean' ? value : fallback;
  const port = Number(raw.sshPort);
  return {
    ...(typeof raw.id === 'string' && raw.id ? { id: raw.id } : {}),
    label: text(raw.label, base.label), mode,
    profile: PROFILE_IDS.has(String(raw.profile)) ? raw.profile as PandaOsProfile : base.profile,
    deviceName: text(raw.deviceName, base.deviceName), remoteDeviceId: text(raw.remoteDeviceId, ''),
    sshHost: text(raw.sshHost, base.sshHost),
    sshUser: text(raw.sshUser, base.sshUser),
    sshPort: Number.isInteger(port) && port > 0 ? port : base.sshPort,
    installMethod: raw.installMethod === 'iso' ? 'iso' : 'kexec',
    pandaConnect: flag(raw.pandaConnect, base.pandaConnect),
    t3Connect: flag(raw.t3Connect, base.t3Connect),
    t3Direct: flag(raw.t3Direct, base.t3Direct),
    ownRelay: flag(raw.ownRelay, base.ownRelay),
    agentClis: Array.isArray(raw.agentClis)
      ? raw.agentClis.filter((cli): cli is PandaOsAgentCli => CLI_IDS.has(String(cli)))
      : base.agentClis,
    domain: text(raw.domain, base.domain), acmeEmail: text(raw.acmeEmail, base.acmeEmail),
    trustMode: raw.trustMode === 'multi-tenant' ? 'multi-tenant' : 'trusted',
    boatApiUrl: text(raw.boatApiUrl, base.boatApiUrl),
    checkedSteps: Array.isArray(raw.checkedSteps) ? raw.checkedSteps.filter((step): step is string => typeof step === 'string') : [],
  };
}

/** Whether this setup asks for SSH details (shown and saved); `requiresSsh` says whether they must be filled in. */
export const consoleFirstIso = (target: PandaOsTargetInput) =>
  target.mode === 'install-remote' && target.installMethod === 'iso' && !target.sshHost.trim();
export const needsSsh = (target: PandaOsTargetInput) =>
  target.mode === 'install-remote' || (target.mode !== 'boat-server' && target.t3Direct);
/** A USB box does not exist yet, so its Direct T3 host may stay empty (`<host>`); a host typed in is still validated. */
export const requiresSsh = (target: PandaOsTargetInput) => (target.mode === 'install-remote' && target.installMethod === 'kexec') || (target.mode === 'connect' && target.t3Direct);
/* ---------- Own relay gate ---------- */

/** The PandaOS revision this setup's walkthrough pins: the T3 commit when T3 Code is on, else the v0.2.0 tag. */
export const pinnedRevision = (target: PandaOsTargetInput) =>
  target.mode !== 'boat-server' && (target.t3Connect || target.t3Direct) ? PANDAOS_T3_SHA : PANDAOS_V0_2_0_SHA;
/** `rev` is `min` or a later pin. An unknown revision, or no minimum yet, is never assumed new enough. */
export function revisionAtLeast(rev: string, min: string | null, history: readonly string[] = PANDAOS_PIN_HISTORY): boolean {
  if (!min) return false;
  const at = history.indexOf(rev), from = history.indexOf(min);
  return at !== -1 && from !== -1 && at >= from;
}
/** Whether this setup's pinned PandaOS can run its own relay: only then does the wizard offer it or emit `relay = "self"`. */
export const ownRelayReady = (target: PandaOsTargetInput, min: string | null = OWN_RELAY_MIN_PANDAOS, history: readonly string[] = PANDAOS_PIN_HISTORY) =>
  target.mode !== 'boat-server' && revisionAtLeast(pinnedRevision(target), min, history);
/** The own relay is chosen and the pinned PandaOS supports it. */
export const ownRelayOn = (target: PandaOsTargetInput, min: string | null = OWN_RELAY_MIN_PANDAOS, history: readonly string[] = PANDAOS_PIN_HISTORY) =>
  target.ownRelay && ownRelayReady(target, min, history);
/** A pin in user-facing copy: the release tag, never a commit id. */
export const pinLabel = (rev: string) => rev === PANDAOS_V0_2_0_SHA ? PANDAOS_VERSION
  : rev === PANDAOS_T3_SHA ? `the T3 Code build after ${PANDAOS_VERSION}` : 'the pinned build';
/** Why the own-relay card is off for this setup. */
export const ownRelayGateNote = (target: PandaOsTargetInput) =>
  `Needs a newer PandaOS release than ${pinLabel(pinnedRevision(target))}; PandaCode Connect works today.`;

/** Whether this setup installs a `server` and so needs a domain (the ACME email is optional). */
export const needsDomain = (target: PandaOsTargetInput) =>
  target.profile === 'server' && (target.mode === 'install-remote' || target.mode === 'install-usb');

/* ---------- Validation ---------- */

const SHELL_META = /[\s;&|`$<>(){}\\'"*?!#~]/;
/** Host names and IPv4: dot-separated LDH labels; no `_`, no empty label (`..`), no trailing dot, no `:`. */
export const HOST_RE = /^(?=.{1,253}$)(?:[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)*$/;
/** Base domains are lowercase ASCII with a letter-only top-level label. */
export const DOMAIN_RE = /^(?=.{4,253}$)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/;
export const DOMAIN_ERROR = 'Use lowercase letters, digits, dots and dashes (for example boat.example.com).';
export const EMAIL_RE = /^[A-Za-z0-9._%+-]+@(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$/;
/** C0/C1 control characters: pandaos.rs refuses them before trimming, so the wizard does too. */
export const CONTROL_RE = /[\u0000-\u001f\u007f-\u009f]/;
/** Every Unicode format character (`Cf`: bidi overrides, isolates and marks, soft hyphen, zero-width spaces and
 * joiners, BOM, tags, Arabic/Kaithi/Egyptian/musical format marks), the whole U+2060–U+206F block (U+2065 is
 * unassigned but Rust refuses the range), non-ASCII spaces (`Zs`), line/paragraph separators, and invisible fillers
 * (Hangul and Braille blanks, Mongolian and variation selectors, specials): they can make a name read differently.
 * Matches `is_unsafe_label_char` in pandaos.rs and the browser preview. */
export const BIDI_RE = /[\p{Cf}\u00A0\u1680\u2000-\u200A\u2028\u2029\u202F\u205F\u2060-\u206F\u3000\u034F\u115F\u1160\u17B4\u17B5\u180B-\u180F\u2800\u3164\uFE00-\uFE0F\uFFA0\uFFF0-\uFFFF\u{E0000}-\u{E01EF}]/u;
/** pandaos.rs trims only ASCII spaces (`trim_matches(' ')`): an edge NBSP, U+3000 or U+2028 stays and is refused by the
 * field's own rule, where JS `trim()` would silently strip it. Every validation check trims this way. */
export const trimSpaces = (value: string) => value.replace(/^ +| +$/g, '');
/** Length and slicing by Unicode code points (as Rust's `chars()`), so an astral character never splits in two. */
export const codePoints = (value: string) => [...value];

/** Why a saved setup's name is refused, or undefined. Unsafe characters are checked on the raw text, before any
 * trimming (JS `trim()` would strip a BOM or NBSP that Rust keeps and refuses). */
export function labelError(value: string): string | undefined {
  if (CONTROL_RE.test(value)) return 'The name can’t contain control characters.';
  if (BIDI_RE.test(value)) return 'The name can’t contain invisible or text-direction characters.';
  if (/[<>"']/.test(value)) return 'The name can’t contain <, >, " or \'.';
  return codePoints(trimSpaces(value)).length > NAME_MAX ? `Keep the name to ${NAME_MAX} characters or fewer.` : undefined;
}
const IPV4_OCTET = '(?:25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])';
const IPV4_RE = new RegExp(`^${IPV4_OCTET}(?:\\.${IPV4_OCTET}){3}$`);
export const isValidIpv4 = (text: string) => IPV4_RE.test(text);
/** Hex groups in one side of a `::`, or -1. An IPv4 tail (two groups) is allowed only at the very end. */
function ipv6Groups(part: string, tailAllowed: boolean): number {
  if (!part) return 0;
  const items = part.split(':');
  let count = 0;
  for (const [index, item] of items.entries()) {
    if (tailAllowed && index === items.length - 1 && item.includes('.')) {
      if (!isValidIpv4(item)) return -1;
      count += 2;
    } else if (/^[0-9A-Fa-f]{1,4}$/.test(item)) count += 1;
    else return -1;
  }
  return count;
}
/** RFC 4291 text form, bare or fully bracketed: `::` compression and an IPv4-mapped tail are accepted; half
 * brackets (`[::1`), extra colons (`:::::`), ports (`203.0.113.10:22`) and zone ids are not. */
export function isValidIpv6(raw: string): boolean {
  const text = raw.startsWith('[') && raw.endsWith(']') ? raw.slice(1, -1) : raw;
  if (!text.includes(':') || /[^0-9A-Fa-f:.]/.test(text)) return false;
  const halves = text.split('::');
  if (halves.length > 2) return false;
  if (halves.length === 1) return ipv6Groups(text, true) === 8;
  const head = ipv6Groups(halves[0], false), tail = ipv6Groups(halves[1], true);
  return head >= 0 && tail >= 0 && head + tail <= 7;
}
/** A host name, IPv4 address or IPv6 address (bare or bracketed). All-numeric dotted names must be real IPv4. */
export function isValidHost(raw: string): boolean {
  if (raw.includes(':') || raw.startsWith('[')) return isValidIpv6(raw);
  if (/^[0-9.]+$/.test(raw)) return isValidIpv4(raw);
  return HOST_RE.test(raw);
}
export const isValidDomain = (text: string) => text.length <= DOMAIN_MAX && DOMAIN_RE.test(text);
export const isValidEmail = (text: string) => text.length <= EMAIL_MAX && !text.startsWith('-') && EMAIL_RE.test(text);
export const isValidSshUser = (text: string) => /^[A-Za-z_][A-Za-z0-9_.-]{0,31}$/.test(text);
export const isValidDeviceName = (text: string) => /^[A-Za-z0-9][A-Za-z0-9-]*$/.test(text) && text.length <= NAME_MAX;

export const T3_EXCLUSIVE_ERROR = 'Choose either T3 Code Connect or Direct T3 Code, not both.';
export const ACCESS_REQUIRED_ERROR = 'Pick a way to reach the box to continue.';
/** Short enough to stay on one line under the narrow Port field at desktop width. */
export const PORT_ERROR = 'Use 1–65535.';
/** SSH host and user messages stay within 36 characters (one line under their columns, even in Forced Colors bold). */
export const SSH_META_ERROR = 'No spaces, quotes or shell symbols.';
export const SSH_HOST_ERROR = 'Use a host name or an IP address.';
/** A port typed by hand: digits only, 1–65535. `"22a"` is refused instead of being read as 22. */
export function parsePortInput(raw: string): { port: number; error?: string } {
  const text = raw.trim();
  if (!/^[0-9]{1,5}$/.test(text)) return { port: 0, error: PORT_ERROR };
  const port = Number(text);
  return port >= 1 && port <= 65535 ? { port } : { port: 0, error: PORT_ERROR };
}

/** `enter` completes "Enter …"; `noun` starts the other messages. Control characters are checked on the raw text.
 * `short` keeps every message within 36 characters, so errors under the narrow SSH columns stay on one line. */
function textError(raw: string, enter: string, noun: string, short = false): string | undefined {
  if (CONTROL_RE.test(raw)) return short ? 'No control characters.' : `${noun} can’t contain control characters.`;
  const value = trimSpaces(raw);
  if (!value) return `Enter ${enter}.`;
  if (value.startsWith('-')) return `${noun} can’t start with “-”.`;
  if (SHELL_META.test(value)) return short ? SSH_META_ERROR : `${noun} can’t contain spaces, quotes or shell symbols.`;
  return undefined;
}
/** Why a box's device name is refused, or undefined. */
export function nameError(raw: string): string | undefined {
  const name = trimSpaces(raw);
  return textError(raw, 'a device name', 'The device name')
    ?? (name.length > NAME_MAX ? `Keep the device name to ${NAME_MAX} characters or fewer.` : undefined)
    ?? (isValidDeviceName(name) ? undefined : 'Use letters, numbers and dashes, starting with a letter or number.');
}
function domainError(raw: string): string | undefined {
  const domain = trimSpaces(raw);
  return textError(raw, 'the server’s base domain', 'The domain')
    ?? (domain.length > DOMAIN_MAX ? `Keep the domain to ${DOMAIN_MAX} characters or fewer.` : undefined)
    ?? (isValidDomain(domain) ? undefined : DOMAIN_ERROR);
}
function emailError(raw: string): string | undefined {
  const email = trimSpaces(raw);
  return textError(raw, 'an email for TLS certificates', 'The email')
    ?? (email.length > EMAIL_MAX ? `Keep the email to ${EMAIL_MAX} characters or fewer.` : undefined)
    ?? (isValidEmail(email) ? undefined : 'Enter an email like ops@example.com (lowercase domain).');
}
function accessError(target: PandaOsTargetInput, ownRelayMin: string | null): string | undefined {
  if (target.mode === 'boat-server') return undefined;
  if (target.t3Connect && target.t3Direct) return T3_EXCLUSIVE_ERROR;
  const access = target.pandaConnect || target.t3Connect || target.t3Direct || ownRelayOn(target, ownRelayMin);
  const install = isOsInstall(target.mode);
  // A server install needs no access method; connecting an existing server still needs a way in or an agent CLI.
  const exempt = target.profile === 'server' && (install || target.agentClis.length > 0);
  return access || exempt ? undefined : ACCESS_REQUIRED_ERROR;
}

/** Rust's trim uses Unicode White_Space, which excludes the BOM. */
export const trimRemoteDeviceId = (id: string) => id.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '');
export const remoteDeviceIdError = (id: string): string | undefined => /^[!-~]{0,128}$/.test(trimRemoteDeviceId(id)) ? undefined
  : 'Remote device ID must be 128 printable ASCII characters or fewer, with no spaces.';

export function validateTarget(target: PandaOsTargetInput, ownRelayMin: string | null = OWN_RELAY_MIN_PANDAOS): { valid: boolean; errors: Record<string, string> } {
  const entries: [string, string | undefined][] = [];
  if (target.mode !== 'boat-server') entries.push(['deviceName', nameError(target.deviceName)]);
  if (needsSsh(target)) {
    const host = trimSpaces(target.sshHost), user = trimSpaces(target.sshUser), need = requiresSsh(target) || Boolean(host);
    entries.push(['sshHost', need ? textError(target.sshHost, 'a host name or IP', 'The host', true)
      ?? (isValidHost(host) ? undefined : SSH_HOST_ERROR) : undefined]);
    entries.push(['sshUser', need || user ? textError(target.sshUser, 'an SSH user', 'The SSH user', true)
      ?? (isValidSshUser(user) ? undefined : 'Use a Unix user like root.') : undefined]);
    const port = target.sshPort;
    entries.push(['sshPort', Number.isInteger(port) && port >= 1 && port <= 65535 ? undefined : PORT_ERROR]);
  }
  if (needsDomain(target)) {
    const email = trimSpaces(target.acmeEmail) === '' ? undefined : emailError(target.acmeEmail);
    entries.push(['domain', domainError(target.domain)], ['acmeEmail', email]);
  }
  if (target.mode === 'boat-server') entries.push(['boatApiUrl', boatUrlError(target.boatApiUrl)]);
  entries.push(['label', labelError(target.label)], ['access', accessError(target, ownRelayMin)], ['remoteDeviceId', remoteDeviceIdError(target.remoteDeviceId)]);
  const errors = Object.fromEntries(entries.filter((entry): entry is [string, string] => Boolean(entry[1])));
  return { valid: Object.keys(errors).length === 0, errors };
}
/** True when the only Configure problem is the access choice: it is shown once, inline, not in the wizard banner. */
export const accessOnly = (errors: Record<string, string>) => {
  const keys = Object.keys(errors);
  return keys.length === 1 && keys[0] === 'access';
};
/** The wizard-level message for a failed Configure step: specific when only the access choice is wrong. */
export function invalidMessageFor(errors: Record<string, string>): string {
  return accessOnly(errors) ? errors.access : 'Fix the highlighted fields to continue.';
}

/* ---------- boat API URL ---------- */

export const BOAT_URL_SHELL_ERROR = 'The URL can’t contain spaces, quotes or shell symbols.';
export const BOAT_URL_ASCII_ERROR = 'Use plain ASCII characters in the URL (no accented or look-alike letters).';
export const BOAT_URL_SCHEME_ERROR = 'Enter a full URL starting with https:// (for example https://api.boat.example.com/api/v1).';
export const BOAT_URL_CREDENTIALS_ERROR = 'Leave credentials out of the URL; paste the API key below.';
export const BOAT_URL_HOST_ERROR = 'Use a host name like api.boat.example.com or an IP address in the URL.';
export const BOAT_URL_QUERY_ERROR = 'Remove query parameters or fragments from the URL; paste the API key below.';
export const BOAT_URL_LENGTH_ERROR = `Keep the URL to ${URL_MAX} characters or fewer.`;
/** Hint under the boat API URL field: the URL boat's REST API answers on, path included. */
export const BOAT_URL_HINT = 'Include /api/v1 (for example https://api.boat.example.com/api/v1).';
/** `cloud_connect` (cloud/boat.rs) only accepts https://, while the /healthz check also allows http://localhost. */
export const BOAT_CONNECT_HTTPS_ERROR = 'Check /healthz works on localhost, but connecting boat in PandaCode requires an https:// URL.';
/** Shell and glob characters a boat URL never needs (WHATWG URL keeps `&`, `(`, `{`, `!` and `*` in host names). */
const BOAT_URL_META = /[\s'"`$;|<>\\&(){}!*^]/;

/** The boat API URL check shared by the wizard and the browser preview's `pandaos.rs`/`cloud_connect` stand-ins. */
export function boatUrlError(value: string): string | undefined {
  if (CONTROL_RE.test(value)) return 'The URL can’t contain control characters.';
  const raw = trimSpaces(value);
  if (!raw) return 'Enter the boat API URL.';
  if (raw.length > URL_MAX) return BOAT_URL_LENGTH_ERROR;
  // Non-ASCII hosts (look-alike homographs such as a Cyrillic "о") are refused before WHATWG turns them into punycode.
  if (/[^\x20-\x7e]/.test(raw)) return BOAT_URL_ASCII_ERROR;
  if (raw.startsWith('-') || BOAT_URL_META.test(raw)) return BOAT_URL_SHELL_ERROR;
  // `https:host` and `https:/host` parse as URLs too: the literal `scheme://` is required.
  if (/^https?:(?!\/\/)/i.test(raw)) return BOAT_URL_SCHEME_ERROR;
  const authorityError = boatAuthorityError(raw);
  if (authorityError) return authorityError;
  let url: URL;
  try { url = new URL(raw); } catch { return 'Enter a full URL like https://api.boat.example.com/api/v1.'; }
  if (url.username || url.password) return BOAT_URL_CREDENTIALS_ERROR;
  if (url.search || url.hash || /[?#]/.test(raw)) return BOAT_URL_QUERY_ERROR;
  if (!url.hostname || !isValidHost(url.hostname)) return BOAT_URL_HOST_ERROR;
  const local = ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname);
  if (url.protocol !== 'https:' && !(url.protocol === 'http:' && local)) return 'Use https:// (plain http only for localhost).';
  return canonicalBoatUrl(raw).length > URL_MAX ? BOAT_URL_LENGTH_ERROR : undefined;
}

/** The raw authority checks `parse_boat_url` (pandaos.rs) runs before parsing, shared with the browser preview:
 * WHATWG reads `https:///evil.com` and `https:///@evil.com` as `https://evil.com`, drops an empty userinfo
 * (`https://@evil.com`, `https://:@evil.com`) and decodes `%6d` in hosts, so a slash right after `://`, any `@` and any
 * `%` before the first `/` are refused on the raw text. */
export function boatAuthorityError(raw: string): string | undefined {
  const match = /^[a-z][a-z0-9+.-]*:\/\//i.exec(raw);
  if (!match) return undefined;
  const rest = raw.slice(match[0].length), authority = rest.split('/')[0];
  if (rest.startsWith('/')) return BOAT_URL_HOST_ERROR;
  if (authority.includes('@')) return BOAT_URL_CREDENTIALS_ERROR;
  return authority.includes('%') ? BOAT_URL_HOST_ERROR : undefined;
}
export function boatConnectError(apiUrl: string): string | undefined {
  return boatUrlError(apiUrl) ?? (/^https:\/\//i.test(trimSpaces(apiUrl)) ? undefined : BOAT_CONNECT_HTTPS_ERROR);
}

/** The boat server's origin (`https://api.example.com`) from its API URL, or '' when it does not parse. */
export function boatOrigin(apiUrl: string): string {
  try {
    const origin = new URL(apiUrl.trim()).origin;
    return origin === 'null' ? '' : origin;
  } catch { return ''; }
}
/** The API URL without query or fragment (`https://api.example.com/api/v1`), or '' when it does not parse. */
export function boatApiBase(apiUrl: string): string {
  try {
    const url = new URL(apiUrl.trim());
    return url.origin === 'null' ? '' : `${url.origin}${url.pathname.replace(/\/+$/, '')}`;
  } catch { return ''; }
}
/** The parsed, canonical form of a valid boat API URL (`https://API.Example.com/api/v1` → `https://api.example.com/api/v1`):
 * WHATWG-normalised origin plus the path, without the lone `/` of an empty path (as Rust `canonical_boat_url`).
 * Unparseable input is returned trimmed. */
export function canonicalBoatUrl(value: string): string {
  const raw = trimSpaces(value);
  try {
    const url = new URL(raw);
    if (url.origin === 'null') return raw;
    return `${url.origin}${url.pathname === '/' ? '' : url.pathname}`;
  } catch { return raw; }
}
/** The host of a boat API URL (`api.example.com`), or ''. */
export const hostOf = (url: string) => boatOrigin(url).replace(/^https?:\/\//, '');

/** A boat endpoint as questions and announcements name it: the host alone, or host + path when the path is not a
 * default one (`/`, `/api/v1`) or when `other` is another endpoint on the same host, so two teams on one server
 * (`…/team-a/api/v1` and `…/team-b/api/v1`) never read as the same connection. */
export function boatEndpointLabel(url: string, other?: string | null): string {
  const host = hostOf(url);
  if (!host) return '';
  let path: string;
  try { path = new URL(url.trim()).pathname.replace(/\/+$/, '') || '/'; } catch { return host; }
  const sameHost = other && hostOf(other) === host;
  return sameHost || (path !== '/' && path !== '/api/v1') ? `${host}${path}` : host;
}
/* ---------- Shell quoting (pure; used by the walkthrough commands) ---------- */

/** A shell word: plain when it is safe, otherwise single-quoted. Validation keeps real values plain. */
export function shellWord(value: string): string {
  return /^[A-Za-z0-9_@%+=:,./-]+$/.test(value) && !value.startsWith('-') ? value : `'${value.replace(/'/g, `'\\''`)}'`;
}
/** A PowerShell single-quoted string literal. */
export const psQuote = (value: string) => `'${value.replace(/'/g, "''")}'`;
/** OpenSSH wants a bare IPv6 address (`root@::1`), never the bracketed URL form. */
export const bareHost = (host: string) => host.trim().replace(/^\[|\]$/g, '');
/** scp needs IPv6 in brackets (`root@[2001:db8::1]:/path`) so the address's colons aren't read as the path separator. */
export const scpHost = (host: string) => {
  const bare = bareHost(host);
  return bare.includes(':') ? `[${bare}]` : bare;
};

/** A value as one shell word, or its `<placeholder>` single-quoted so a pasted command never reads it as a redirection. */
export const orPlaceholder = (value: string, placeholder: string) => value.trim() ? shellWord(value.trim()) : `'${placeholder}'`;
/** The scp destination `root@<host>:<path>`, quoted as one shell word (zsh would glob an unquoted `[…]`). */
export const scpDestination = (host: string, path: string) =>
  shellWord(bareHost(host) ? `root@${scpHost(host)}:${path}` : `root@<host>:${path}`);
export const sshDestination = (target: PandaOsTargetInput, os?: PandaOsHostOs) =>
  os === 'windows' ? psQuote((target.sshUser.trim() || '<user>') + '@' + (bareHost(target.sshHost) || '<host>'))
    : `${orPlaceholder(target.sshUser, '<user>')}@${orPlaceholder(bareHost(target.sshHost), '<host>')}`;
export const sshPortFlag = (target: PandaOsTargetInput) => `-p ${target.sshPort || 22} `;
/** A safe hostname from the device name: lowercase `[a-z0-9-]`, no edge hyphens, 1–63 characters, else `pandaos`. */
export function hostnameSlug(name: string): string {
  const trim = (value: string) => value.replace(/^-+|-+$/g, '');
  const slug = trim(trim(name.trim().toLowerCase().replace(/[^a-z0-9-]+/g, '-').replace(/-{2,}/g, '-')).slice(0, 63));
  return slug || 'pandaos';
}

/* ---------- Native storage ---------- */

/** The wire record for `pandaos_save_target`: only the fields this setup uses, so a value typed for another mode
 * never blocks saving. No secret ever travels here. */
export function toWire(target: PandaOsTargetInput, ownRelayMin: string | null = OWN_RELAY_MIN_PANDAOS): PandaOsWireInput {
  const boatMode = target.mode === 'boat-server', ssh = needsSsh(target), domain = needsDomain(target);
  const name = boatMode ? (target.label.trim() || hostOf(target.boatApiUrl) || 'boat server') : target.deviceName.trim();
  return {
    ...(target.id ? { id: target.id } : {}),
    name: codePoints(name).slice(0, NAME_MAX).join(''), mode: target.mode, profile: boatMode ? 'server' : target.profile,
    remoteDeviceId: trimRemoteDeviceId(target.remoteDeviceId),
    host: ssh ? target.sshHost.trim() : '', sshUser: ssh ? target.sshUser.trim() : '',
    sshPort: ssh ? target.sshPort : DEFAULT_SSH_PORT,
    installMethod: target.installMethod,
    domain: domain ? target.domain.trim() : '', acmeEmail: domain ? target.acmeEmail.trim() : '',
    untrustedTenants: domain && target.trustMode === 'multi-tenant',
    connectPandaCode: !boatMode && target.pandaConnect,
    connectT3Code: !boatMode && target.t3Connect,
    t3Direct: !boatMode && target.t3Direct,
    // Never stored as on while the pinned PandaOS cannot run its own relay.
    ownRelay: ownRelayOn(target, ownRelayMin),
    agentClis: boatMode ? [] : [...target.agentClis],
    boatApiUrl: !boatMode ? '' : boatUrlError(target.boatApiUrl) ? target.boatApiUrl.trim() : canonicalBoatUrl(target.boatApiUrl),
    checkedSteps: [...target.checkedSteps],
  };
}

/** A stored target as the wizard edits it. */
export function fromWire(raw: Partial<PandaOsWireTarget> | Record<string, unknown>): PandaOsTarget {
  const wire = (raw ?? {}) as Record<string, unknown>;
  const boatMode = wire.mode === 'boat-server', name = typeof wire.name === 'string' ? wire.name : '';
  const target = normalizeTarget({
    id: wire.id, mode: wire.mode, profile: wire.profile,
    label: boatMode ? name : '', deviceName: boatMode ? 'pandaos' : name || 'pandaos', remoteDeviceId: wire.remoteDeviceId,
    sshHost: wire.host, sshUser: typeof wire.sshUser === 'string' && wire.sshUser ? wire.sshUser : undefined,
    sshPort: wire.sshPort, installMethod: wire.installMethod,
    pandaConnect: wire.connectPandaCode, t3Connect: wire.connectT3Code, t3Direct: wire.t3Direct, ownRelay: wire.ownRelay, agentClis: wire.agentClis,
    domain: wire.domain, acmeEmail: wire.acmeEmail, trustMode: wire.untrustedTenants === true ? 'multi-tenant' : 'trusted',
    boatApiUrl: wire.boatApiUrl, checkedSteps: wire.checkedSteps,
  });
  const id = typeof wire.id === 'string' ? wire.id : '';
  return { ...target, id, createdAt: Number(wire.createdAt) || 0, updatedAt: Number(wire.updatedAt) || 0 };
}
export const fromWireSnapshot = (raw: PandaOsWireSnapshot): PandaOsSnapshot => ({
  sshInstalled: Boolean(raw?.sshInstalled),
  targets: Array.isArray(raw?.targets) ? raw.targets.map(fromWire) : [],
});

/* ---------- Names and summaries ---------- */

/** A setup's name everywhere (fleet, hero, prompts): the name it is saved under (a boat server's label, a box's device
 * name), else the host or server it points at, else a generic title. The host goes in `targetSubtitle`. */
export function targetTitle(target: PandaOsTargetInput): string {
  const boat = target.mode === 'boat-server';
  const name = boat ? target.label.trim() : target.label.trim() || target.deviceName.trim();
  const where = boat ? hostOf(target.boatApiUrl) : needsSsh(target) ? bareHost(target.sshHost) : '';
  return name || where || (boat ? 'boat server' : 'PandaOS box');
}
/** The access choices of a box, for summaries ("PandaCode Connect, Direct T3 Code"). */
export function accessSummary(target: PandaOsTargetInput): string {
  const items = [
    target.pandaConnect && 'PandaCode Connect', target.t3Connect && 'T3 Code Connect', target.t3Direct && 'Direct T3 Code',
  ];
  return items.filter(Boolean).join(', ') || 'None';
}
/** The access channels a box is reached by ("PandaCode Connect · Direct T3 (203.0.113.10)"), or ''. */
function accessChannels(target: PandaOsTargetInput): string {
  const host = bareHost(target.sshHost);
  return [
    target.pandaConnect && 'PandaCode Connect', target.t3Connect && 'T3 Code Connect',
    target.t3Direct && (host ? `Direct T3 (${host})` : 'Direct T3'),
  ].filter(Boolean).join(' · ');
}
/** A fleet card's detail line. Never repeats what the card's chips already say (setup type, profile title): where it
 * points and how it is reached. Connect: access channels and agent CLI count; remote install: `user@host · kexec/ISO`
 * (+ the API host for servers); USB: the API host for servers, else the access channels; boat: the API endpoint. */
export function targetSubtitle(target: PandaOsTargetInput): string {
  if (target.mode === 'boat-server') {
    const endpoint = boatEndpointLabel(target.boatApiUrl);
    return (endpoint === hostOf(target.boatApiUrl) ? boatOrigin(target.boatApiUrl) : endpoint) || 'No API URL';
  }
  const api = needsDomain(target) && target.domain.trim() ? `api.${target.domain.trim()}` : '';
  const channels = accessChannels(target);
  if (target.mode === 'install-remote') {
    const host = bareHost(target.sshHost), user = target.sshUser.trim() || 'root';
    return [host ? `${user}@${host}` : 'No host yet', target.installMethod === 'iso' ? 'ISO' : 'kexec', api].filter(Boolean).join(' · ');
  }
  if (target.mode === 'install-usb') return ['USB', target.profile === 'server' ? api || 'No domain yet' : channels].filter(Boolean).join(' · ');
  const clis = target.agentClis.length ? plural(target.agentClis.length, 'agent CLI') : '';
  return [channels, clis].filter(Boolean).join(' · ') || 'No access channel';
}
/** Launch: the summary rows; `keyText` describes the boat key for boat-server setups. */
export function launchSummaryRows(target: PandaOsTargetInput, keyText: string): [string, string][] {
  if (target.mode === 'boat-server') {
    return [['Setup', modeInfo(target.mode).title], ['API host', boatEndpointLabel(target.boatApiUrl) || '—'], ['Key', keyText]];
  }
  const clis = AGENT_CLIS.filter(cli => target.agentClis.includes(cli.id)).map(cli => cli.label).join(', ') || 'None';
  const where = consoleFirstIso(target) ? 'Provider console (live ISO)'
    : needsSsh(target) && target.sshHost.trim() ? `${target.sshUser}@${target.sshHost}:${target.sshPort}` : target.deviceName;
  return [
    ['Setup', modeInfo(target.mode).title], ['Target', where], ['Profile', profileInfo(target.profile).title],
    ['Access', accessSummary(target)], ['Agent CLIs', clis],
    ...(needsDomain(target) ? [['API host', `api.${target.domain}`] as [string, string]] : []),
  ];
}
