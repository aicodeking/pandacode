/* PandaOS walkthrough (Settings → Connections → PandaOS). Pure and DOM-free: the copy-ready commands per setup and
 * the walkthrough checklist (the setup agent's prompt lives in pandaos-prompt.ts, which imports this module). Facts follow PandaOS v0.2.0
 * (`AGENT_SETUP.md`, `docs/install.md`) and commit 50bf8e0 for T3 Code flows. Downloads, provenance and flashing live in
 * pandaos-walkthrough-download.ts; boat server steps in pandaos-walkthrough-server.ts. Imports only those two and
 * pandaos-core.ts (never pandaos-model.ts or pandaos-prompt.ts, which import this module), so there is no import cycle. */
import {
  AGENT_CLIS, OWN_RELAY_MIN_PANDAOS, PANDAOS_REPO, boxLogin, PANDAOS_T3_SHA, PANDAOS_V0_2_0_SHA, PANDAOS_VERSION, REMOTE_DEVICE_ID_CMD, bareHost, hostnameSlug, orPlaceholder,
  ownRelayOn, pinnedRevision, psQuote, scpHost, shellWord, sshDestination, sshPortFlag,
} from './pandaos-core';
import type {
  PandaOsAgentCli, PandaOsChecklistItem, PandaOsCommandBlock, PandaOsHostOs, PandaOsLiveContext, PandaOsPhase, PandaOsTargetInput,
} from './pandaos-core';
import {
  BOOT_ENTRY, attestBlock, block, downloadBlock, flashBlock, isoName, kexecBlocks, port22Note,
} from './pandaos-walkthrough-download';
import { boatClientBlocks, dnsBlock, multiTenant, serverSetupBlocks, usesBuild } from './pandaos-walkthrough-server';

export { SIGNER_WORKFLOW, SOURCE_REF } from './pandaos-walkthrough-download';

export const T3_SHORT = PANDAOS_T3_SHA.slice(0, 7), V0_2_0_SHORT = PANDAOS_V0_2_0_SHA.slice(0, 7);
export const T3_COMMIT_WORDING = `pinned commit ${T3_SHORT}…, which includes t3-connect`;
export const RELEASE_WORDING = `pinned tag ${PANDAOS_VERSION} (commit ${V0_2_0_SHORT}…)`;
const FLAKE_URL_PREFIX = `github:${PANDAOS_REPO}/`;
export const FLAKE_NIX = '/etc/pandaos/flake.nix';
const REBUILD = 'sudo nixos-rebuild switch --flake /etc/pandaos#pandaos';

export const usesT3 = (target: PandaOsTargetInput) => target.mode !== 'boat-server' && (target.t3Connect || target.t3Direct);
/** USB and virtual-ISO installs boot the v0.2.0 ISO, which predates t3-connect: they switch to the T3 commit on first boot. */
const t3FromIso = (target: PandaOsTargetInput) => usesT3(target)
  && (target.mode === 'install-usb' || (target.mode === 'install-remote' && target.installMethod === 'iso'));
/** Setups whose box may still run v0.2.0 (ISO installs and existing boxes): they get the update-for-t3 step. */
export const needsT3Update = (target: PandaOsTargetInput) => t3FromIso(target) || (usesT3(target) && target.mode === 'connect');
const usesKexec = (target: PandaOsTargetInput) => target.mode === 'install-remote' && target.installMethod === 'kexec';
/** kexec installs built from the T3 commit: flake.nix still tracks the release channel. */
export const usesKexecT3 = (target: PandaOsTargetInput) => usesKexec(target) && usesT3(target);

/* A comment-aware rewrite in portable POSIX awk (gawk, mawk, BSD awk). It tracks Nix `/* … *\/` block comments across
 * lines, `#` line comments, "…" strings and ''…'' strings, copies every comment verbatim, and only inspects active code.
 * Every active `inputs.pandaos.url` must be the exact one-line form `inputs.pandaos.url = "<prefix><ref>";` with a ref from
 * `ok`, and exactly one must exist; only that active string is rewritten to `to`. Any other active value (release-lts,
 * a second pandaos assignment anywhere, an unterminated comment or string) fails with exit 1, and the caller never writes flake.nix. */
const FLAKE_AWK = [
  'BEGIN { n = split(ok, acc, " "); Q = sprintf("%c", 39) }',
  String.raw`BEGIN { assignment = "(^|[^A-Za-z0-9_-])inputs[ \t]*[.][ \t]*pandaos[ \t]*[.][ \t]*url[ \t]*=([^=]|$)"; }`,
  String.raw`BEGIN { pandaos_assign = "(^|[^A-Za-z0-9_-])pandaos[ \t]*([.][ \t]*url[ \t]*)?=([^=]|$)"; }`,
  '{ line = $0; L = length(line); code = ""; norm = ""; nstr = 0; ss = 0; se = 0; qs = 0; cont = ins; i = 1;',
  'while (i <= L) { c = substr(line, i, 1); d = substr(line, i, 2);',
  'if (blk) { if (d == "*/") { blk = 0; i += 2 } else i++; continue }',
  String.raw`if (ins == 1) { if (c == "\\") { code = code d; i += 2; continue } if (c == "\"") { ins = 0; if (nstr == 1 && !se) se = i;`
    + String.raw` token = qs ? substr(line, qs + 1, i - qs - 1) : ""; norm = norm (token ~ /^[A-Za-z_][A-Za-z0-9_-]*$/ ? token : "\""); } code = code c; i++; continue }`,
  String.raw`if (ins == 2) { if (d == Q Q) { t = substr(line, i + 2, 1); if (t == Q || t == "$" || t == "\\") { code = code substr(line, i, 3);`
    + ' i += 3; continue } ins = 0; code = code d; norm = norm d; i += 2; continue } code = code c; i++; continue }',
  'if (c == "#") break;',
  'if (d == "/*") { blk = 1; code = code " "; norm = norm " "; i += 2; continue }',
  'if (d == "${") bad = 1;',
  String.raw`if (c == "\"") { ins = 1; qs = i; if (++nstr == 1) ss = i; code = code c; i++; continue } else if (d == Q Q) { ins = 2; nstr++; code = code d; norm = norm d; i += 2;`
    + ' continue }',
  'code = code c; norm = norm c; i++ }',
  'active = active " " norm;',
  'if (norm ~ assignment) {',
  String.raw`if (cont || nstr != 1 || code !~ /^[ \t]*inputs\.pandaos\.url[ \t]*=[ \t]*"[^"]*"[ \t]*;[ \t]*$/) bad = 1;`,
  'else { v = substr(line, ss + 1, se - ss - 1); r = substr(v, length(pre) + 1); hit = 0;',
  'if (tolower(substr(v, 1, length(pre))) == tolower(pre)) for (k = 1; k <= n; k++) if (r == acc[k]) hit = 1;',
  'if (!hit) bad = 1; else { matched++; if (r != to) line = substr(line, 1, ss) substr(v, 1, length(pre)) to substr(line, se) } } }',
  'print line }',
  'END { tmp_active = active; if (gsub(assignment, "", active) != 1 || gsub(pandaos_assign, "", tmp_active) != 1 || blk || ins || bad || matched != 1) exit 1 }',
].join(' ');
/** Rewrite flake.nix only when the awk guard succeeds: its output goes to a temp file, which is installed beside
 * flake.nix and renamed over it (atomic), so a refused or failed run leaves flake.nix byte-for-byte untouched. */
const flakeRewrite = (ok: string[], to: string, want: string) => `( tmp="$(mktemp)" && trap 'rm -f "$tmp"' EXIT && `
  + `{ awk -v pre=${FLAKE_URL_PREFIX} -v ok='${ok.join(' ')}' -v to=${to} '${FLAKE_AWK}' ${FLAKE_NIX} >"$tmp" || { echo 'Unexpected `
  + `${FLAKE_NIX}: it needs exactly one active inputs.pandaos.url on ${want}; nothing was changed.' >&2; false; }; } && `
  + `sudo install -m 0644 "$tmp" ${FLAKE_NIX}.new && sudo mv -f ${FLAKE_NIX}.new ${FLAKE_NIX} )`;

/** Pin the input (verified by the awk guard) before updating the lock and rebuilding. */
const T3_PIN_STEPS = [
  flakeRewrite(['release', PANDAOS_VERSION, PANDAOS_T3_SHA], PANDAOS_T3_SHA, `the release channel, ${PANDAOS_VERSION} or the T3 commit`),
  'sudo nix flake update pandaos --flake /etc/pandaos',
  REBUILD,
  // `|| false`: a missing command's exit status is unspecified in POSIX (dash says 127, bash 1); this makes it 1.
  '{ command -v t3-connect || false; }',
];
const HAS_T3 = 'command -v t3-connect >/dev/null 2>&1';
const T3_SKIP = "echo 't3-connect is already installed; skipping T3 pin.'";
/** Boxes that already ship `t3-connect` (a later release) are never re-pinned, so a newer release is never downgraded to
 * the T3 commit: the guard prints the skip note and succeeds without touching flake.nix. `skip` runs after the note
 * (the merged first-boot rebuild still has to rebuild). */
const t3Update = (skip: string[] = [], multiline = false) => multiline
  ? [`if ${HAS_T3}; then`, `  ${[T3_SKIP, ...skip].join(' &&\n  ')}`, 'else', `  ${T3_PIN_STEPS.join(' &&\n  ')}`, 'fi'].join('\n')
  : `if ${HAS_T3}; then ${[T3_SKIP, ...skip].join(' && ')}; else ${T3_PIN_STEPS.join(' && ')}; fi`;
export const T3_UPDATE_COMMAND = t3Update();
/** Kept for callers that join the update steps; it is one guarded command now. */
export const T3_UPDATE_COMMANDS: readonly string[] = [T3_UPDATE_COMMAND];
/** The same command laid out one step per line (`&&` at each line end keeps the pin one chain). */
const T3_UPDATE_DISPLAY = t3Update([], true);
/** Undoes the T3 pin once a signed release includes the T3 commit, so the box follows the release channel again. */
export const T3_RETURN_TO_RELEASE = [flakeRewrite([PANDAOS_T3_SHA, 'release'], 'release', 'the T3 commit or the release channel'),
  'sudo panda-update run'].join(' && ');
/** Commit-pinned boxes (Connect, USB and virtual-ISO installs): the URL itself names the commit, so the box stays put. */
export const T3_PINNED_NOTE = `Pinning ${FLAKE_NIX} to commit ${T3_SHORT} keeps the box on ${T3_SHORT}: auto-updates report no new release `
  + `and won’t resume on their own. Once a PandaOS release includes ${T3_SHORT}, return to the release channel with: `
  + `${T3_RETURN_TO_RELEASE}`;
/** kexec T3 installs build from the T3 commit but keep the release URL, so the signed update tools refuse them. The
 * release branch moves; only the v0.2.0 base commit is pinned, so the note never claims the branch sits at it (and names
 * no branch URL, so the pinning sweep needs no allowance for it). */
export const T3_KEXEC_NOTE = `On this kexec install ${FLAKE_NIX} still tracks the PandaOS release branch rather than a commit, while the `
  + `box runs T3 commit ${T3_SHORT} on top of the pinned ${PANDAOS_VERSION} base (${V0_2_0_SHORT}), so panda-agents-install and panda-update `
  + `are refused by panda-update-verify until the release branch includes ${T3_SHORT}; `
  + 'install agent CLIs by writing agents.nix and running nixos-rebuild switch instead.';
/** agents.nix is the whole declarative list: a rebuild removes any CLI it does not name. */
export const AGENTS_NIX_REPLACES = 'Writing /etc/pandaos/agents.nix replaces the declarative CLI list rather than merging: keep every CLI '
  + 'you want installed selected (especially on an existing box), or the rebuild removes the unselected ones.';
const T3_AGENTS_NIX_NOTE = 'Writes /etc/pandaos/agents.nix and rebuilds from the box’s locked flake, so it works on both commit-pinned and '
  + 'kexec T3 boxes (AGENT_SETUP.md locked-version fallback).';
/** AGENT_SETUP.md:278-287, the locked-version fallback: write agents.nix and rebuild from the box's locked flake.
 * Chained with `&&`, so the rebuild never runs when `tee` fails. */
export const agentsNixCommands = (clis: readonly PandaOsAgentCli[]) => [
  `printf '%s\\n' '{ ... }: { pandaos.agents.clis = [ ${clis.map(cli => `"${cli}"`).join(' ')} ]; }' |`,
  '  sudo tee /etc/pandaos/agents.nix >/dev/null &&',
  `  ${REBUILD} &&`,
  '  sudo panda-agents sync --user agent && sudo panda-agents doctor --user agent',
];
/** The PandaOS commit a setup follows: the T3 commit when a T3 option is on, else the v0.2.0 release commit. */
export const pandaosRev = pinnedRevision;
export const agentSetupUrl = (target: PandaOsTargetInput) =>
  `https://raw.githubusercontent.com/${PANDAOS_REPO}/${pandaosRev(target)}/AGENT_SETUP.md`;
export const AGENT_SETUP_PINNED_URL = `https://raw.githubusercontent.com/${PANDAOS_REPO}/${PANDAOS_V0_2_0_SHA}/AGENT_SETUP.md`;
export const RELEASE_URL = `https://github.com/${PANDAOS_REPO}/releases/tag/${PANDAOS_VERSION}`;

/** A prebuilt server's mandatory first-boot rebuild and the T3 update merge into one rebuild. */
const t3MergedRebuild = (target: PandaOsTargetInput) => t3FromIso(target) && target.profile === 'server' && !usesBuild(target);
const REBOOT_IF_KERNEL_CHANGED = 'cmp -s /run/booted-system/kernel-params /run/current-system/kernel-params || sudo reboot';

/* ---------- Connect ---------- */

/** First boot of a v0.2.0 ISO install (or an existing v0.2.0 box) with T3 Code: pin /etc/pandaos to the T3 commit. */
export function t3UpdateBlock(target: PandaOsTargetInput): PandaOsCommandBlock {
  const merged = t3MergedRebuild(target);
  // The reboot check runs only after the whole update chain succeeded, never after a failure.
  const serverIso = t3FromIso(target) && target.profile === 'server';
  const command = serverIso ? `${t3Update([REBUILD], true)} &&\n  { ${REBOOT_IF_KERNEL_CHANGED}; }` : T3_UPDATE_DISPLAY;
  const lead = target.mode === 'connect'
    ? `Required on ${PANDAOS_VERSION} boxes; when \`command -v t3-connect\` already succeeds it prints a skip note and changes nothing.`
    : `The ${PANDAOS_VERSION} ISO predates t3-connect (a box that already has it skips the pin).`;
  const mergedNote = merged ? ' It also replaces the mandatory first-boot rebuild (the prebuilt ISO system keeps the placeholder domain '
    + 'until it succeeds).' : '';
  const rebootNote = serverIso ? ' Agree on the reboot first: it only reboots when the kernel parameters changed.' : '';
  const detail = `${lead} This pins inputs.pandaos.url in ${FLAKE_NIX} to ${T3_COMMIT_WORDING}, so `
    + 'every later rebuild stays on it, then updates the lock and rebuilds once. It needs a network, is safe to rerun '
    + `(an already-pinned flake.nix is accepted), and stops early if flake.nix tracks anything else. ${T3_PINNED_NOTE}${mergedNote}${rebootNote}`;
  const title = merged ? 'Update for T3 Code and rebuild (mandatory)' : 'Update PandaOS for T3 Code';
  return { id: 'update-for-t3', title, detail, audience: 'box', command, language: 'sh' };
}

/** The v0.2.0 ISO's first-boot prompt on tty8 (docs/install.md "After the first boot"); the p/b/N picker came later. */
export const TTY8_NOTE = 'On a fresh USB install, the first boot asks on tty8 “Connect this box to PandaCode now? [y/N]”. '
  + 'If you already answered y, run panda-connect status --json first. Skip explicit sign-in only if it reports "signedIn":true, '
  + '"service":"active", and the intended deviceName. On prebuilt v0.2.0 installs, first-boot sign-in can fail if no hostname was '
  + 'configured. If any check fails, run sudo panda-connect sign-in --device-name <name> with the intended name.';

function pandaConnectBlocks(target: PandaOsTargetInput): PandaOsCommandBlock[] {
  const device = orPlaceholder(target.deviceName, '<device-name>');
  const desktop = target.profile === 'desktop' ? ' On the desktop you can also click PandaCode in the dock.' : '';
  return [
    block('local-connect', 'Sign in to PandaCode Connect here', 'local', '', 'This computer and the box sign in with the same GitHub '
      + 'account. Task content stays end-to-end encrypted.', { language: 'text', detects: 'remote-signed-in' }),
    block('panda-connect', 'Sign the box in to PandaCode Connect', 'private', `sudo panda-connect sign-in --device-name ${device}`,
      'Run it yourself: it prints a GitHub device code. Approve it with the same GitHub account you use in PandaCode.'
      + `${desktop}${target.mode === 'install-usb' ? ` ${TTY8_NOTE}` : ''}`, { detects: 'device-online' }),
    block('panda-connect-verify', 'Check the box is connected', 'box', 'panda-connect status --json', 'Look for "signedIn":true and '
      + `"service":"active". The box then shows up here as ${target.deviceName.trim() || 'your device'}. `
      + `Run ${REMOTE_DEVICE_ID_CMD} on the box. `
      + 'Compare the full deviceId with the ID in PandaCode’s box-confirmation chooser.', { detects: 'device-online' }),
  ];
}

function t3Blocks(target: PandaOsTargetInput, os: PandaOsHostOs): PandaOsCommandBlock[] {
  if (!target.t3Connect && !target.t3Direct) return [];
  // A remote install's SSH fields are the installer's root login: the installed box takes panda@host:22 instead.
  const installed = target.mode === 'install-remote';
  // Explicit -p 22: a ~/.ssh/config Port for this host (from the old provider OS) must not override it.
  const ssh = installed ? { ...target, sshUser: 'panda', sshPort: 22 } : target;
  const tunnel = `ssh ${sshPortFlag(ssh)}-N -L 3773:127.0.0.1:3773 -- ${sshDestination(ssh, os)}`;
  const why = installed ? ' Installed PandaOS disables root SSH and listens on port 22, so the tunnel signs in as panda, not the '
    + 'installer’s root login.' : usbDirectSshNote(target);
  const want = target.t3Connect ? '"signedIn":true and "service":"active"' : '"service":"active"';
  return [
    ...(target.t3Connect ? [
      block('t3-connect', 'Sign the box in to T3 Code Connect', 'private', 'sudo t3-connect sign-in',
        'Open the printed link on your phone or laptop and approve the code in your T3 Code account.'),
      block('t3-approve', 'Approve your T3 Code devices', 'private', 'sudo t3-connect devices\nsudo t3-connect approve \'<CODE>\'',
        'Approve only codes shown on devices you started connecting yourself. Replace <CODE> with the code on that device.'),
    ] : []),
    ...(target.t3Direct ? [block('t3-direct', 'Start T3 Code on the box and pair', 'private', 'sudo t3-connect start\nsudo t3-connect pair',
      'pair prints a one-time link: keep it private. Run sudo t3-connect unlink first if the box used T3 Code Connect.')] : []),
    block('t3-verify', 'Check T3 Code is running', 'box', 't3-connect status --json',
      `Look for ${want}. If not, read sudo journalctl -u t3code-sign-in -o cat -b (sign-in) or t3-connect logs -b, in your own private `
        + 'terminal: sign-in logs can show device codes.'),
    ...(target.t3Direct ? [block('t3-tunnel', 'Forward T3 Code to this computer', 'local', tunnel,
      `Keep this open, then open the pairing link: it points at http://127.0.0.1:3773.${why}`, { language: os === 'windows' ? 'powershell' : 'sh' })] : []),
  ];
}

function agentCliBlocks(target: PandaOsTargetInput): PandaOsCommandBlock[] {
  if (!target.agentClis.length) return [];
  const launches = AGENT_CLIS.filter(cli => target.agentClis.includes(cli.id)).map(cli => `sudo -iu agent ${cli.launch}`);
  const locked = usesT3(target), kexec = usesKexecT3(target) ? ` ${T3_KEXEC_NOTE}` : '';
  const detail = locked ? `Installs the chosen CLIs for the shared agent user. ${T3_AGENTS_NIX_NOTE}${kexec} ${AGENTS_NIX_REPLACES}`
    : `Installs the chosen CLIs for the shared agent `
      + `user.${target.mode === 'install-usb' ? ' The first-boot picker on tty8 can do this too.' : ''}`;
  const install = locked ? agentsNixCommands(target.agentClis).join('\n') : `sudo panda-agents-install ${target.agentClis.join(' ')}`;
  return [
    block('agent-clis', 'Install the agent CLIs', 'box', install, detail),
    block('agent-sign-in', 'Sign each CLI in to its provider', 'private', launches.join('\n'),
      'Provider sign-ins happen in a private session; never paste API keys into an agent chat.'),
    block('agent-doctor', 'Sync and check the agent CLIs', 'box',
      'sudo panda-agents sync --user agent && sudo panda-agents doctor --user agent',
      'Run after the provider sign-ins: syncs the shared agent user and reports anything still missing.'),
  ];
}

/* ---------- Own relay (`services.pandacode-host.relay = "self"`) ---------- */

export const OWN_RELAY_LINE = '  services.pandacode-host.relay = "self";';
const EXTRA_NIX = '/etc/pandaos/extra.nix';
/** PandaOS's own one-step switch (panda-connect.sh `own-relay on`; the server desktop menu's PandaCode Connect › Turn on
 * own relay runs the same): it checks the server's PandaCode build, adds the relay line to /etc/pandaos/extra.nix (the
 * earlier module is imported unchanged and kept as extra.nix.before-own-relay), rebuilds, and puts the earlier
 * extra.nix back when the rebuild fails before switching. It changes nothing on a server whose relay is already on. */
export const OWN_RELAY_COMMAND = 'sudo panda-connect own-relay on';
export const OWN_RELAY_VERIFY = 'systemctl is-active panda-relay.service && sudo test -S /run/panda-relay/tunnel.sock && echo relay-ready';

function ownRelayBlocks(target: PandaOsTargetInput): PandaOsCommandBlock[] {
  // A remote install's SSH fields are the installer's root login: the installed box takes panda@host:22.
  const { user, port } = boxLogin(target);
  // Prose, not a shell word: the bare host, or a plain placeholder.
  const host = bareHost(target.sshHost) || '<server address>';
  return [
    block('own-relay', 'Turn on the server’s own relay', 'box', OWN_RELAY_COMMAND, 'The same as the server desktop menu’s PandaCode '
      + 'Connect › Turn on own relay. It checks that the server’s PandaCode build supports the own relay, adds '
      + `${OWN_RELAY_LINE.trim()} to ${EXTRA_NIX} (an existing module is kept as extra.nix.before-own-relay and imported unchanged) `
      + 'and rebuilds; if the rebuild fails, the earlier extra.nix is put back. The server then runs panda-relay.service and signs '
      + 'its own PandaCode host in by itself: no GitHub account and no code.'),
    block('own-relay-verify', 'Check the relay is running', 'box', OWN_RELAY_VERIFY, 'Look for "active" and relay-ready. If not, read '
      + 'journalctl -u panda-relay on the box.'),
    block('own-relay-connect', 'Connect this computer to the server’s relay', 'local', '', 'In PandaCode open Settings → Connections → '
      + `PandaOS → Connect to PandaOS, keep SSH (recommended) and enter host ${host}, user ${user}, port ${port}. Your SSH key must already `
      + `log in without a password, and ${user} must be in the server’s panda-connect group (panda is by default). Approve in the browser `
      + 'only if the page shows the same key fingerprint as the Connect to PandaOS dialog. No code is needed over SSH.', { language: 'text' }),
  ];
}

function connectBlocks(target: PandaOsTargetInput, os: PandaOsHostOs, ownRelay: boolean): PandaOsCommandBlock[] {
  return [
    // The server's own relay replaces PandaCode Connect's GitHub sign-in for the box.
    ...(ownRelay ? ownRelayBlocks(target) : target.pandaConnect ? pandaConnectBlocks(target) : []),
    ...(needsT3Update(target) && !t3FromIso(target) ? [t3UpdateBlock(target)] : []),
    ...t3Blocks(target, os),
    ...agentCliBlocks(target),
  ];
}

/** A prebuilt server's first boot: the mandatory rebuild, or the T3 update when it replaces that rebuild. */
function firstBootBlocks(target: PandaOsTargetInput): PandaOsCommandBlock[] {
  if (t3FromIso(target)) return [t3UpdateBlock(target)];
  if (target.profile !== 'server' || usesBuild(target)) return [];
  return [{
    id: 'first-boot-rebuild', title: 'Rebuild on first boot (mandatory)', audience: 'box', language: 'sh',
    detail: 'The prebuilt ISO system still has the placeholder domain until this succeeds; it needs a network. Agree on the reboot first: '
      + 'it only reboots when the kernel parameters changed.',
    command: `${REBUILD} &&\n  { ${REBOOT_IF_KERNEL_CHANGED}; }`,
  }];
}
/** Track B after the install: first-boot rebuild (prebuilt installs), runtime and HTTPS checks, guest images (B3), owner key and CLI (B4), sign-in. */
const installTail = (target: PandaOsTargetInput, os: PandaOsHostOs) => [
  ...firstBootBlocks(target),
  ...(target.profile === 'server' ? [...serverSetupBlocks(target, os), ...boatClientBlocks(target, os)] : []),
];

/* ---------- Install ---------- */

function firmwareCheck(target: PandaOsTargetInput): string {
  return [
    'uname -m                                   # must print x86_64',
    'test -d /sys/firmware/efi/efivars && echo UEFI',
    'sudo od -An -j4 -N1 -tu1 /sys/firmware/efi/efivars/SecureBoot-*   # must print 0',
    ...(target.profile === 'server' ? ['test -c /dev/kvm && echo KVM'] : []),
    'lsblk -o PATH,TYPE,SIZE,MODEL,SERIAL,TRAN,MOUNTPOINT',
  ].join('\n');
}

/** The kexec installer is a generic NixOS image: panda-install is built from the flake pinned to an immutable commit
 * (docs/install.md "Hosted server over ssh (kexec)"): v0.2.0's, or the T3 commit so the box gets `t3-connect`.
 * `--yes` stays off so the disk confirmation still asks. */
const kexecBuild = (target: PandaOsTargetInput) => [
  `nix --extra-experimental-features "nix-command flakes" build --impure --out-link pi --expr '`,
  `  let f = builtins.getFlake "github:${PANDAOS_REPO}?rev=${pandaosRev(target)}"; in`,
  '  f.packages.x86_64-linux.panda-install.override {',
  `    systems.${target.profile} = f.nixosConfigurations.${target.profile}.config.system.build.toplevel; }'`,
].join('\n');

function installCommand(target: PandaOsTargetInput): string {
  const kexec = usesKexec(target), remote = target.mode === 'install-remote', tenants = multiTenant(target);
  // --user panda sets the fresh-install login; --hostname names the box.
  const flags = [`--profile ${target.profile}`, ...(usesBuild(target) ? ['--build'] : []), '--user panda',
    `--hostname ${shellWord(hostnameSlug(target.deviceName))}`].join(' ');
  const acme = target.acmeEmail.trim() ? ` --acme-email ${shellWord(target.acmeEmail.trim())}` : '';
  const server = target.profile !== 'server' ? [] : [
    `--domain ${orPlaceholder(target.domain, '<domain>')}${acme}`,
    `--untrusted-tenants ${tenants ? 'true' : 'false'}`,
    ...(tenants ? ["--vm-domain '<vm-domain>' --desktop-domain '<desktop-domain>' --dns-provider '<provider>'"] : []),
  ];
  // Remote boxes (and USB boxes reached by the Direct T3 Code tunnel) are only reachable by key afterwards: pass it.
  const access = remote ? ["--sudo-nopasswd --ssh-key '<your-public-key>'"]
    : target.mode === 'install-usb' && target.t3Direct ? ["--ssh-key '<your-public-key>'"] : [];
  const extra = kexec ? ['--extra-config /root/extra.nix'] : tenants ? [`--extra-config ${remote ? '/home/panda/extra.nix' : '/path/to/extra.nix'}`] : [];
  const run = [`${kexec ? './pi/bin/panda-install' : 'sudo panda-install'} ${flags}`, ...server, ...access, ...extra].join(' \\\n  ');
  return kexec ? `rm -f pi &&\n${kexecBuild(target)} &&\n${run}` : run;
}
const T3_ISO_NOTE = ` T3 Code: the ${PANDAOS_VERSION} ISO predates t3-connect; the first-boot update step below switches the installed box `
  + `to commit ${T3_SHORT}.`;
const MULTI_TENANT_DETAIL = 'Multi-tenant: before installing, compute the Caddy DNS plugin’s SRI hash with a dry build (it fails with '
  + '“got: sha256-…”), put it and services.boat.gateway.environmentFile in extra.nix, and use VM and desktop domains on a registrable '
  + 'domain separate from the API’s. Write /var/lib/secrets/caddy-dns.env only after the first boot, then restart caddy.';

function preflightBlock(target: PandaOsTargetInput, os: PandaOsHostOs): PandaOsCommandBlock {
  const kexec = usesKexec(target), server = target.profile === 'server', windows = os === 'windows';
  // Minimal rescue images often lack sudo: root runs the checks directly.
  const sudo = target.sshUser.trim() === 'root' ? '' : 'sudo ';
  const checks = [
    'uname -m', 'test -d /sys/firmware/efi/efivars && echo UEFI', `${sudo}od -An -j4 -N1 -tu1 /sys/firmware/efi/efivars/SecureBoot-*`,
    ...(server ? ['test -c /dev/kvm && echo KVM'] : []),
    ...(kexec ? ['free -h', `${sudo}test -s /root/.ssh/authorized_keys && ${sudo}ssh-keygen -lf /root/.ssh/authorized_keys`] : []),
    'lsblk -o PATH,TYPE,SIZE,MODEL,SERIAL,TRAN,MOUNTPOINT',
  ].join('; ');
  const big = server || target.profile === 'desktop' ? 'this profile' : 'server or desktop';
  const ram = kexec ? ` The kexec installer builds in RAM: at least 8 GiB, 16 GiB or more for ${big}. root’s authorized_keys `
    + 'fingerprints must print: confirm it lists your own key (not a provider stub), or you can’t reconnect after kexec.' : '';
  return {
    id: 'preflight', title: 'Test SSH and the hardware', audience: 'local', language: windows ? 'powershell' : 'sh',
    detail: `Needs x86_64, UEFI and a SecureBoot byte of 0${server ? ', with KVM' : ''}.${ram} Keep the disk list: the agent shows `
      + 'it again before any erase.',
    command: `ssh ${sshPortFlag(target)}-- ${sshDestination(target, os)} ${windows ? psQuote(checks) : `'${checks}'`}`,
  };
}

const KEY_ONLY = 'SSH is key-only and root can’t log in afterwards, so pass your public key.';

/** --sudo-nopasswd installs without --password-hash leave the local password unset, which the desktop greeter needs. */
const DESKTOP_GREETER_NOTE = ' Desktop greeter: --sudo-nopasswd (without --password-hash) leaves the local password unset on remote '
  + 'installs, so set one over SSH (sudo passwd panda) or set pandaos.desktop.autologinUser in extra.nix before signing in at the console.';

export const ISO_LIVE_NETWORK_NOTE = 'Check whether your provider supplies DHCP before installing. For static IP, use nmcli at the '
  + 'provider’s web or IPMI console to configure the live ISO before SSHing in. Find the uplink with nmcli device status and use the '
  + 'provider’s address, prefix, gateway and DNS.';
export const ISO_STATIC_CONFIG_NOTE = 'For static IP, write the persistent network settings to extra.nix on the live ISO, matching the '
  + 'uplink by MAC as shown in docs/install.md. Include them in the same extra.nix as any tenant settings. Add --extra-config '
  + '/home/panda/extra.nix to sudo panda-install --build so networking works after reboot.';
export function isoOfflineRecoveryNote(target: PandaOsTargetInput): string {
  const server = target.profile === 'server';
  const rebuild = usesT3(target) ? 'Run the walkthrough’s T3 update step next, with networking up, to pin T3 and rebuild.'
    : 'Once networking works, run ' + REBUILD + '.';
  return 'If you installed offline without --build, keep the provider console attached and sign in there on first boot. '
    + 'For static IP, find the uplink with nmcli device status and restore temporary networking with '
    + 'sudo nmcli con add type ethernet con-name live-static ifname <iface> ipv4.method manual ipv4.addresses <addr/prefix> '
    + 'ipv4.gateway <gw> ipv4.dns "<dns>" && sudo nmcli con up live-static. Use the provider’s values and write the persistent '
    + 'static settings to /etc/pandaos/extra.nix. ' + rebuild
    + (server && !usesT3(target) ? ' The rebuild is mandatory to activate the configured domain. After the rebuild succeeds, '
      + 'agree on the reboot, then run ' + REBOOT_IF_KERNEL_CHANGED + '.' : '')
    + ' Confirm ip addr and ip route before detaching the console.'
    + (server ? ' Run the live server verification step before importing guest images.' : '');
}
export const ISO_CONSOLE_NOTE = 'Keep the provider console available until SSH to the installed system succeeds after unmounting the ISO and rebooting.';

function remoteInstallDetail(target: PandaOsTargetInput): string {
  const greeter = target.profile === 'desktop' ? DESKTOP_GREETER_NOTE : '';
  const network = target.installMethod === 'iso' ? ` ${ISO_STATIC_CONFIG_NOTE}` : '';
  return remoteInstallLead(target) + network + greeter;
}
function remoteInstallLead(target: PandaOsTargetInput): string {
  const kexec = target.installMethod === 'kexec';
  if (multiTenant(target)) {
    return MULTI_TENANT_DETAIL + (usesKexecT3(target) ? ` ${T3_KEXEC_NOTE}` : !kexec && usesT3(target) ? T3_ISO_NOTE : '');
  }
  if (kexec) {
    const which = usesT3(target) ? T3_COMMIT_WORDING : RELEASE_WORDING, t3 = usesKexecT3(target) ? ` ${T3_KEXEC_NOTE}` : '';
    return `Builds panda-install from the flake at ${which}. ${KEY_ONLY} The agent confirms every /dev path with you.${t3}`;
  }
  return `${KEY_ONLY} If you install offline without --build, run sudo panda-install --ssh-key '<your-public-key>' … yourself at the `
    + `virtual console; never type a password into the agent chat. The agent confirms every /dev path with `
    + `you.${usesT3(target) ? T3_ISO_NOTE : ''}`;
}

function isoRebootBlock(target: PandaOsTargetInput): PandaOsCommandBlock {
  return target.mode === 'install-usb'
    ? block('iso-reboot', 'Remove the USB stick and reboot into PandaOS', 'box', '',
      'After the installer finishes, unplug the USB stick and reboot into the installed PandaOS system. Sign in at the console, '
      + `or over SSH as panda if you passed --ssh-key.${usbDirectSshNote(target)}`, { language: 'text' })
    : block('iso-reboot', 'Unmount the virtual ISO and reboot into PandaOS', 'box', '',
      'After the installer finishes, unmount the virtual ISO in your server provider’s panel and reboot into the installed PandaOS '
      + `system. ${isoOfflineRecoveryNote(target)} `
      + `Verify the new SSH host key over a trusted channel and reconnect as panda. ${ISO_CONSOLE_NOTE}`, { language: 'text' });
}

function remoteBlocks(target: PandaOsTargetInput, os: PandaOsHostOs, ownRelay: boolean): PandaOsCommandBlock[] {
  const kexec = target.installMethod === 'kexec', server = target.profile === 'server';
  const blocks: PandaOsCommandBlock[] = [...(kexec ? [preflightBlock(target, os)] : []), ...(server ? [dnsBlock(target)] : [])];
  if (kexec) blocks.push(...kexecBlocks(target, os));
  else {
    const address = bareHost(target.sshHost.trim() || '<live-iso-ip>');
    const login = shellWord(`panda@${address}`);
    const extraDestination = `panda@${scpHost(address)}:/home/panda/extra.nix`;
    const scp = os === 'windows' ? psQuote(extraDestination) : shellWord(extraDestination);
    blocks.push(downloadBlock(target.profile, os, usesT3(target) ? T3_ISO_NOTE : ''), attestBlock(os, isoName(target.profile)), {
      id: 'iso-boot', title: 'Boot the ISO in the provider console', audience: 'box', language: 'sh',
      detail: 'Mount the verified ISO from the provider’s virtual media or rescue console and boot it in UEFI mode with Secure Boot off. '
        + 'On the live console, authorize your SSH key as the panda user and check the live IP. An SSH hardware check before booting '
        + 'the ISO is optional and applies only if the server already boots an OS with SSH and you entered its host. '
        + `After connecting to the live ISO, check the firmware and list the disks there. To upload extra.nix when needed, run scp -P 22 -- extra.nix ${scp}; `
        + `use /home/panda/extra.nix as the --extra-config path.${port22Note(target)} ${ISO_LIVE_NETWORK_NOTE} ${ISO_CONSOLE_NOTE}${usesT3(target) ? T3_ISO_NOTE : ''}`,
      command: "mkdir -p ~/.ssh && chmod 700 ~/.ssh &&\necho '<your-public-key>' >> ~/.ssh/authorized_keys && "
        + `chmod 600 ~/.ssh/authorized_keys && sudo systemctl start sshd && ip -brief addr\n# then, from this computer:\n# ssh -p 22 -- ${login}`,
    });
  }
  blocks.push({
    id: 'launch-agent', title: 'Let the setup agent install PandaOS', audience: 'local', command: '', language: 'text',
    detail: 'It follows AGENT_SETUP.md, shows lsblk before any erase, and hands you every sign-in and password.',
  }, {
    id: 'install', title: 'Install (the agent pauses for your disk choice)', detail: remoteInstallDetail(target),
    audience: 'box', command: installCommand(target), language: 'sh',
  });
  if (kexec) {
    blocks.push({
      id: 'boot-entry', title: 'Check the network and boot entry, then reboot', audience: 'box', command: BOOT_ENTRY,
      detail: 'PandaOS leaves EFI variables alone: mount the installed system to check the built network config, register its boot entry '
        + 'and keep the provider’s PXE entry first. After the reboot, verify the new SSH host key over a trusted channel before you '
        + 'replace the known_hosts entry.',
      language: 'sh',
    });
  } else {
    blocks.push(isoRebootBlock(target));
  }
  return [...blocks, ...installTail(target, os), ...connectBlocks(target, os, ownRelay)];
}

/** Direct T3 Code tunnels over SSH, and installed PandaOS only takes keys: the optional installer key prompt is required. */
export const USB_SSH_KEY_NOTE = 'Direct T3 Code: installed PandaOS is SSH-key-only, so the install command passes --ssh-key: replace '
  + '<your-public-key> with your SSH public key. Without a key the T3 Code SSH tunnel fails with “Permission denied”.';
export function usbDirectSshNote(target: PandaOsTargetInput): string {
  const user = target.sshUser.trim() || 'panda', port = target.sshPort || 22, host = bareHost(target.sshHost) || '<host>';
  if (target.mode !== 'install-usb' || !target.t3Direct || (user === 'panda' && port === 22)) return '';
  return ` panda-install --user panda provisions panda@${host} on port 22 for first boot. Connect there first, or provision the custom `
    + `user or port with --build --extra-config before switching to ${user}@${host} on port ${port}. Use the configured destination for boxes `
    + 'that already have those SSH settings.';
}
function usbBlocks(target: PandaOsTargetInput, os: PandaOsHostOs, ownRelay: boolean): PandaOsCommandBlock[] {
  const server = target.profile === 'server';
  const lead = multiTenant(target) ? MULTI_TENANT_DETAIL
    : 'Type the password at the console prompt yourself. Wired network, or nmtui for Wi-Fi after reboot.';
  const installDetail = `${lead}${target.t3Direct ? ` ${USB_SSH_KEY_NOTE}` : ''}${usbDirectSshNote(target)}${usesT3(target) ? T3_ISO_NOTE : ''}`;
  return [
    ...(server ? [dnsBlock(target)] : []),
    downloadBlock(target.profile, os, usesT3(target) ? T3_ISO_NOTE : ''),
    attestBlock(os, isoName(target.profile)),
    flashBlock(os, isoName(target.profile)),
    {
      id: 'boot', title: 'Boot the stick and check the firmware', audience: 'box', command: firmwareCheck(target),
      detail: 'Boot in UEFI mode with Secure Boot off. Pick the OS disk from the lsblk list; nothing is erased yet.',
      language: 'sh',
    },
    {
      id: 'install', title: 'Install PandaOS', detail: installDetail, audience: 'private', command: installCommand(target), language: 'sh',
    },
    isoRebootBlock(target),
    ...installTail(target, os),
    ...connectBlocks(target, os, ownRelay),
  ];
}

/* ---------- Phases and checklist ---------- */

const PREPARE_STEPS = new Set([
  'preflight', 'dns', 'download', 'attest', 'flash', 'record-network', 'kexec', 'extra-template', 'upload-extra', 'held-disks',
]);
const INSTALL_STEPS = new Set(['iso-boot', 'boot', 'launch-agent', 'install', 'iso-reboot', 'boot-entry']);
const SERVER_STEPS = new Set([
  'first-boot-rebuild', 'dns-credentials', 'server-verify', 'guest-images', 'guest-images-full', 'owner-key', 'boat-token-cleanup', 'boat-cli', 'healthz', 'boat-login', 'boat-whoami',
  'boat-connect',
]);
/** The walkthrough section of a step: Prepare → Install PandaOS → Configure server → Connect. Connect-only and boat
 * server setups are one Connect section; the T3 update sits with the server steps for ISO server installs. */
function phaseOf(block: PandaOsCommandBlock, target: PandaOsTargetInput): PandaOsPhase {
  if (target.mode === 'connect' || target.mode === 'boat-server') return 'Connect';
  if (PREPARE_STEPS.has(block.id)) return 'Prepare';
  if (INSTALL_STEPS.has(block.id)) return 'Install PandaOS';
  if (SERVER_STEPS.has(block.id) || (block.id === 'update-for-t3' && target.profile === 'server' && t3FromIso(target))) return 'Configure server';
  return 'Connect';
}
export const PANDAOS_PHASES: PandaOsPhase[] = ['Prepare', 'Install PandaOS', 'Configure server', 'Connect'];

/** `ownRelayMin` is OWN_RELAY_MIN_PANDAOS: while the pinned PandaOS predates it, `relay = "self"` is never emitted. */
export function buildSetupCommands(target: PandaOsTargetInput, os: PandaOsHostOs = 'macos', ownRelayMin: string | null = OWN_RELAY_MIN_PANDAOS): PandaOsCommandBlock[] {
  const ownRelay = ownRelayOn(target, ownRelayMin);
  const blocks = target.mode === 'connect' ? connectBlocks(target, os, ownRelay)
    : target.mode === 'install-remote' ? remoteBlocks(target, os, ownRelay)
      : target.mode === 'install-usb' ? usbBlocks(target, os, ownRelay) : boatClientBlocks(target, os);
  return blocks.map(block => ({ ...block, phase: phaseOf(block, target) }));
}

export function buildChecklist(target: PandaOsTargetInput, context: PandaOsLiveContext): PandaOsChecklistItem[] {
  const proven = (block: PandaOsCommandBlock) => block.detects === 'remote-signed-in' ? context.remoteSignedIn
    : block.detects === 'device-online' ? context.matchedDeviceOnline
      : block.detects === 'boat-connected' ? context.boatConnected : false;
  return buildSetupCommands(target).map(block => {
    const detected = proven(block);
    const done = detected || target.checkedSteps.includes(block.id);
    return { id: block.id, title: block.title, audience: block.audience, detected, done };
  });
}

/** What to announce when live state changes: a matched box coming online and steps PandaCode just ticked itself. */
export function liveAnnouncements(target: PandaOsTargetInput, before: PandaOsLiveContext, now: PandaOsLiveContext): string[] {
  const was = new Set(buildChecklist(target, before).filter(item => item.detected).map(item => item.id));
  const ticked = buildChecklist(target, now).filter(item => item.detected && !was.has(item.id)).map(item => `Step done: ${item.title}`);
  const cameOnline = !before.matchedDeviceOnline && now.matchedDeviceOnline;
  const online = cameOnline ? [`${target.deviceName.trim() || 'Your PandaOS box'} is online`] : [];
  return [...online, ...ticked];
}
