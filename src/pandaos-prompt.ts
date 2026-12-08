/* PandaOS setup agent prompt (Settings → Connections → PandaOS → Launch): the pinned runbook, the user's choices and
 * the hard safety gates that fit this setup type. Pure and DOM-free. pandaos-model.ts re-exports it. */
import { PANDAOS_REPO, PANDAOS_T3_SHA, PANDAOS_V0_2_0_SHA, PANDAOS_VERSION, REMOTE_DEVICE_ID_CMD, bareHost, boatApiBase, fromWire, modeInfo, needsDomain, needsSsh,
  ownRelayOn, profileInfo, sshDestination, sshPortFlag, targetTitle, toWire } from './pandaos-core';
import type { PandaOsHostOs, PandaOsTargetInput } from './pandaos-core';
import {
  AGENTS_NIX_REPLACES, FLAKE_NIX, ISO_CONSOLE_NOTE, ISO_LIVE_NETWORK_NOTE, isoOfflineRecoveryNote, ISO_STATIC_CONFIG_NOTE, RELEASE_URL, RELEASE_WORDING, SIGNER_WORKFLOW, SOURCE_REF, T3_COMMIT_WORDING, T3_KEXEC_NOTE, T3_PINNED_NOTE,
  T3_SHORT, T3_UPDATE_COMMAND, TTY8_NOTE, USB_SSH_KEY_NOTE, agentSetupUrl, agentsNixCommands, buildSetupCommands, needsT3Update, t3UpdateBlock, usbDirectSshNote, usesKexecT3, usesT3,
} from './pandaos-walkthrough';
import { BOAT_CLI_ENDPOINT_NOTE, BOAT_LOGIN_GUARD, GUEST_IMAGE_CHOICE, boatCliInvocation, boatEndpointConfigHint, boatLoginCommand, boatWhoamiCommand, healthCheckCommand, multiTenant, serverVerifyBlock } from './pandaos-walkthrough-server';

/** docs/install.md pinned to the T3 commit, beside AGENT_SETUP.md; v0.2.0 kexec setups read it at the v0.2.0 commit instead,
 * the same revision as their AGENT_SETUP.md, so the two pinned copies never disagree. */
export const INSTALL_DOC_URL = 'https://raw.githubusercontent.com/AICodeKing/pandaos/' + PANDAOS_T3_SHA + '/docs/install.md';
const installDocUrl = (target: PandaOsTargetInput) => usesT3(target) ? INSTALL_DOC_URL
  : `https://raw.githubusercontent.com/${PANDAOS_REPO}/${PANDAOS_V0_2_0_SHA}/docs/install.md`;
/** The runbook line: kexec installs also follow docs/install.md "Hosted server over ssh (kexec)". */
function runbookLine(target: PandaOsTargetInput, runbook: string): string {
  const assets = `Release assets: ${RELEASE_URL}.`;
  if (target.mode !== 'install-remote' || target.installMethod !== 'kexec') {
    return `Read and follow ${agentSetupUrl(target)} (${runbook}). Use only this pinned copy. ${assets}`;
  }
  return `Read and follow ${agentSetupUrl(target)} (${runbook}) and ${installDocUrl(target)} ("Hosted server over ssh (kexec)", same `
    + `revision). Use only these pinned copies. ${assets}`;
}

const yes = (on: boolean) => on ? 'yes' : 'no';
/** The display lines of a chained command as one line (each line already ends in `|` or `&&`). */
const oneLine = (lines: string[]) => lines.map(line => line.trim()).join(' ');

function t3PromptLines(target: PandaOsTargetInput): string[] {
  const lines: string[] = [];
  if (needsT3Update(target) && isInstall(target) && target.profile === 'server') {
    const update = t3UpdateBlock(target);
    lines.push('After the ISO is removed and networking works on first boot, run this T3 update before live server verification '
      + 'and guest image import. Agree on the reboot first.\n```sh\n' + update.command + '\n```\n' + T3_PINNED_NOTE);
  } else if (needsT3Update(target)) {
    const when = target.mode === 'connect'
      ? `Before t3-connect (required on ${PANDAOS_VERSION} boxes)`
      : `This install boots the ${PANDAOS_VERSION} ISO, so on first boot (before t3-connect)`;
    lines.push(`${when}, have me run on the box, in one rebuild: \`${T3_UPDATE_COMMAND}\`. It is safe to rerun: it accepts a `
      + 'flake.nix that tracks the release channel or is already pinned to that commit (and refuses anything else), pins '
      + `inputs.pandaos.url in ${FLAKE_NIX} so later rebuilds stay on it, and checks \`command -v t3-connect\` afterwards. When \`t3-connect\` is already installed (a later release ships it), it `
      + `prints a skip note and changes nothing, so a newer release is never pinned back to ${T3_SHORT}. ${T3_PINNED_NOTE}`);
  }
  if (usesKexecT3(target)) lines.push(`${T3_KEXEC_NOTE} Do NOT run \`sudo panda-agents-install\` or \`panda-update\` on this box.`);
  if (usesT3(target) && target.agentClis.length) {
    lines.push(`Agent CLIs on this T3 box: write /etc/pandaos/agents.nix and rebuild from the box’s locked flake (works whether `
      + `flake.nix is commit-pinned to ${T3_SHORT} or still tracks the release channel): \`${oneLine(agentsNixCommands(target.agentClis))}\`. `
      + `${AGENTS_NIX_REPLACES} Confirm the full CLI list with me before writing it.`);
  }
  if (target.t3Direct) {
    const ssh = target.mode === 'install-remote' ? { ...target, sshPort: 22 } : target;
    lines.push(`When opening the Direct T3 SSH tunnel, use the walkthrough command with explicit ${sshPortFlag(ssh).trimEnd()}.`);
  }
  if (target.mode === 'install-usb' && target.t3Direct) lines.push(USB_SSH_KEY_NOTE);
  return lines;
}

/** The revision an install ends on: T3 setups say so instead of claiming plain v0.2.0. */
const installRev = (target: PandaOsTargetInput) => usesT3(target) ? `(${PANDAOS_VERSION} base + T3 commit ${T3_SHORT})` : PANDAOS_VERSION;
const GOALS: Record<PandaOsTargetInput['mode'], (target: PandaOsTargetInput) => string> = {
  'connect': () => 'Connect my existing PandaOS box (it already has `sudo panda-connect`). Follow Track C / A2 for connect-only, then A3 for agent '
    + 'CLIs. Do not reinstall anything.',
  'install-remote': target => target.installMethod === 'kexec'
    ? `Install PandaOS ${installRev(target)} on my remote server over SSH (SSH + kexec into the NixOS installer, per docs/install.md "Hosted server over ssh (kexec)"), then connect it.`
    : `Install PandaOS ${installRev(target)} on my remote server by booting from the provider’s virtual ISO console, then connect it.`,
  'install-usb': target => `Guide me through installing PandaOS ${installRev(target)} on a local x86_64 PC from a USB stick `
    + `(Track ${target.profile === 'server' ? 'B2' : 'A1'}), then connect it. I flash and boot the stick myself; you guide me and verify.`,
  'boat-server': () => 'Verify my self-hosted PandaOS boat server (Track B4/C): check /healthz, help me sign the `boat` CLI in privately, and '
    + `confirm the signed-in account using the shell-specific command below.`,
};

function choiceLines(target: PandaOsTargetInput): string[] {
  if (target.mode === 'boat-server') return [`- boat API URL: ${boatApiBase(target.boatApiUrl) || '<not set>'}`];
  const host = bareHost(target.sshHost);
  // A USB box with Direct T3 Code uses the configured SSH user and port (panda:22 by default); no host, no SSH line.
  const ssh = isVirtualIso(target) ? `panda@${host || '<live-iso-ip>'} (live ISO, port 22)`
    : target.mode === 'install-usb' ? (host ? `${target.sshUser.trim() || 'panda'}@${host} (port ${target.sshPort || 22})` : '')
    : needsSsh(target) ? `${target.sshUser.trim() || '<user>'}@${host || '<host>'} (port ${target.sshPort || 22})` : 'not used';
  const domain = target.domain.trim() || '<domain>';
  const trust = target.trustMode === 'trusted' ? 'trusted single owner (--untrusted-tenants false)'
    : 'multi-tenant (--untrusted-tenants true with --build, --vm-domain, --desktop-domain, --dns-provider and --extra-config; needs separate '
      + 'registrable tenant domains, the Caddy DNS plugin SRI hash from a dry build, DNS-01 TLS, the operator checklist and an external penetration '
      + 'test)';
  return [
    `- Profile: ${target.profile} (${profileInfo(target.profile).title})`,
    `- Device name: ${target.deviceName.trim() || 'pandaos'}`,
    ...(ssh ? [`- SSH target: ${ssh}`] : []),
    ...(target.mode === 'install-remote' ? [`- Install method: ${target.installMethod === 'kexec' ? 'SSH + kexec' : 'virtual ISO console'}`] : []),
    `- PandaCode Connect: ${yes(target.pandaConnect)} · T3 Code Connect: ${yes(target.t3Connect)} · Direct T3 Code over SSH tunnel: ${yes(target.t3Direct)}${ownRelayOn(target) ? ' · Server’s own relay (services.pandacode-host.relay = "self"; follow the walkthrough’s own-relay steps): yes' : ''}`,
    `- Host agent CLIs: ${target.agentClis.length ? target.agentClis.join(', ') : 'none'}`,
    ...(needsDomain(target) ? [
      `- Domain: ${domain} (API at api.${domain}; DNS records are created before the install)`,
      `- ACME email: ${target.acmeEmail.trim() || 'none (optional; omit --acme-email)'}`,
      `- Trust model: ${trust}`,
    ] : []),
  ];
}

const isInstall = (target: PandaOsTargetInput) => target.mode === 'install-remote' || target.mode === 'install-usb';

const isVirtualIso = (target: PandaOsTargetInput) => target.mode === 'install-remote' && target.installMethod === 'iso';

const DISK_GATE = 'Before ANY disk erase, format, flash, partition or RAID-metadata clear: list the disks on the machine doing the write (Linux: '
  + '`lsblk -o PATH,TYPE,SIZE,MODEL,SERIAL,TRAN,MOUNTPOINT`; macOS: `diskutil list`; Windows: the device picker in Rufus or balenaEtcher), show me '
  + 'the full list, name the exact whole-disk device, and STOP until I confirm that exact device in my own words. Confirm the USB stick, OS disk and '
  + 'any data disk separately. List the disks again after every reboot or device change. Never pass `--yes` to `panda-install` and never pipe '
  + 'confirmations into it (`yes | …`, `echo y | …`): always show me the disk list and wait for my explicit confirmation.';
const DISK_APPROVAL_GATE = 'The install chat is locked in Ask first mode at the app and backend layer. The backend also disables Agent Teams. '
  + 'Run read-only inspection in separate tool calls. Never chain a destructive disk command (panda-install --disk, dd, or kexec) with read-only '
  + 'inspection commands. Submit each destructive operation as a single standalone command in its own tool call so my native approval prompt '
  + 'isolates the exact target host, operation, and verified disk identity (whole-device path, model, size, and serial when available). '
  + 'Wait for my approval of all three before executing it.';
const hardwareGate = (target: PandaOsTargetInput) => (isVirtualIso(target)
  ? 'After booting the live ISO, verify the install target there: ' : 'Verify the install target first: ')
  + '`uname -m` is x86_64, `test -d /sys/firmware/efi/efivars` '
  + `succeeds (UEFI), and the SecureBoot efivar byte is 0${target.profile === 'server' ? ', and `test -c /dev/kvm` succeeds' : ''}. If any check `
  + 'fails, stop and tell me what to change in firmware.';
const SECRETS_GATE = 'Never print, echo, log, capture or commit secrets: passwords or password hashes, API keys and tokens, the boat owner token, '
  + '`/etc/pandaos/local.nix`, GitHub or T3 Code device codes, verification or pairing URLs. Never read or edit `/etc/pandaos/local.nix`; use '
  + '`/etc/pandaos/agents.nix` and `/etc/pandaos/extra.nix`.';
const BOAT_SECRETS_GATE = 'Never print, echo, log, capture or commit secrets: the boat API key or owner token, passwords and provider tokens. '
  + 'The key only ever reaches the guarded sign-in using the per-endpoint config command from my own private terminal and PandaCode’s key field, never a command line or this chat.';
const HUMAN_GATE = 'Hand human-only steps to me and wait for my confirmation: BIOS/UEFI settings and boot selection, GitHub and T3 Code device '
  + 'approvals, pairing links, DNS records, sudo passwords and provider sign-ins. Tell me the exact command to run in my own private terminal; only '
  + 'check machine-readable status (for example `panda-connect status --json`) afterwards.';
const CONNECT_HUMAN_GATE = 'Hand human-only steps to me and wait for my confirmation: GitHub and T3 Code device approvals, pairing links, sudo '
  + 'passwords and provider sign-ins. Tell me the exact command to run in my own private terminal; only check machine-readable status afterwards.';
const SSH_GATE = 'Before connecting to a new SSH host (never use StrictHostKeyChecking=no or unapproved accept-new) or replacing a known-hosts '
  + 'entry, show me the SSH host fingerprint and wait for my OK.';
const KEXEC_NETWORK_GATE = 'Network lockout: for a remote install, before kexec confirm root’s `authorized_keys` already holds my SSH key, and record '
  + '`ip -brief addr`, `ip route`, the uplink MAC and `/etc/resolv.conf`. Write or upload `/root/extra.nix` only after reconnecting to the RAM-backed '
  + 'installer on explicit port 22 (`ssh -p 22 -- root@<host>`, `scp -P 22`), matching the uplink by MAC and keeping any static address. Before rebooting, verify the built network config and the `efibootmgr` '
  + 'UEFI boot entry; if either is wrong, stop and tell me.';
const isoNetworkGate = (target: PandaOsTargetInput) => `Network lockout on a virtual ISO install. ${ISO_LIVE_NETWORK_NOTE} `
  + `${ISO_STATIC_CONFIG_NOTE} Use the static-network example in ${installDocUrl(target)}. ${isoOfflineRecoveryNote(target)} ${ISO_CONSOLE_NOTE}`;
/** PandaOS mounts /tmp as tmpfs (`boot.tmp.useTmpfs = true`), about half the RAM. */
const GUEST_STAGING_GATE = 'Stage guest image downloads in a disk-backed temp dir under /var/tmp, never /tmp: '
  + '`tmp="$(mktemp -d /var/tmp/pandaos-guest.XXXXXX)" && trap \'rm -rf "$tmp"\' EXIT`. PandaOS mounts /tmp as RAM-backed tmpfs '
  + '(`boot.tmp.useTmpfs = true`), so the ~5 GB full guest image can hit ENOSPC on an 8 GiB host. Use the walkthrough’s guest image commands, '
  + 'which already do this.';
const USB_UNMOUNT_GATE = 'Before dd on a USB stick, verify ISO attestation, then require a successful unmount and verify that the whole device and all its children '
  + 'have zero remaining mounts. On macOS and Linux require USB transport and bind the disk identity before you attest a private staged ISO copy. Then recheck its hash on the root-owned copy and recheck the disk identity in the sudo shell that pins both file descriptors for dd. Use the hardened Flash the USB stick walkthrough command. If any check fails, stop before writing.';
const ATTEST_FLAGS_TEXT = `with \`--signer-workflow ${SIGNER_WORKFLOW}\`, \`--source-ref ${SOURCE_REF}\` and \`--source-digest ${PANDAOS_V0_2_0_SHA}\``;
const INSTALL_PROVENANCE_GATE = 'Never flash an ISO, import guest images, or use a boat CLI binary if checksum verification or `gh attestation verify` '
  + 'fails or is skipped. Attest ISOs, guest images and the downloaded `boat` binary in its temp folder (never run install.sh, and never run or '
  + `install boat before it passes) ${ATTEST_FLAGS_TEXT}; if any check fails, delete the download and stop.`;
const BOAT_PROVENANCE_GATE = 'Never install or run a downloaded `boat` binary unless its boat_SHA256SUMS check and `gh attestation verify` both '
  + `passed in its temp folder ${ATTEST_FLAGS_TEXT} (never run install.sh); if any check fails, delete the download and stop.`;
const CONNECT_PROVENANCE_GATE = 'Install software only from the box’s pinned PandaOS flake (`agents.nix` plus `nixos-rebuild`, or '
  + '`panda-agents-install`); never curl-pipe an installer or run an unverified binary.';
const readOnlyGate = (target: PandaOsTargetInput) => target.mode === 'boat-server'
  ? `Start with the read-only /healthz check below. Use the account check for your shell below after private sign-in. This setup only verifies the server.`
  : 'Start with read-only health checks (`panda-connect status --json`, `t3-connect status --json`, `panda-agents doctor`) and ask me before any '
    + 'rebuild or change to `/etc/pandaos`. Never reinstall, repartition or erase anything.';

function boatHttpGates(target: PandaOsTargetInput, os?: PandaOsHostOs): string[] {
  // The prompt can be handed to an agent on a different workstation, so give both commands when its shell is unspecified.
  const shells: PandaOsHostOs[] = os ? [os] : ['linux', 'windows'];
  const commands = (make: typeof healthCheckCommand) => shells.map(shell => {
    const powershell = shell === 'windows';
    return `${powershell ? 'Windows PowerShell' : 'macOS or Linux sh'}\n` + '```' + `${powershell ? 'powershell' : 'sh'}\n`
      + make(target, shell) + '\n```';
  }).join('\n');
  return [
    'For /healthz, use the exact hardened command below for your shell in place of the runbook’s plain curl -fsS. '
      + 'Proceed only if the check prints OK for HTTP 200 with zero redirects. Use HTTPS with TLS 1.2+ for remote origins.\n'
      + commands(healthCheckCommand),
    'For boat CLI sign-in, have me pipe the key from my password manager into the whole guarded command in my private terminal. '
      + 'In sh, the command is one ( … ) subshell, so pipe straight into it. ' + BOAT_LOGIN_GUARD + '\n' + commands(boatLoginCommand),
    'After private sign-in, use the account check below. It clears ambient Boat credentials, uses the saved endpoint config, '
      + 'and checks /v1/me directly over HTTPS with TLS 1.2+ and zero redirects.\n' + commands(boatWhoamiCommand),
  ];
}

function liveServerGate(target: PandaOsTargetInput): string {
  const check = serverVerifyBlock(target);
  const credentials = multiTenant(target) ? 'After first boot or any required reboot, have me run the DNS credentials walkthrough step in '
    + 'a private terminal on the server and confirm Caddy restarted. Then run the live server check. ' : '';
  return credentials + 'Before guest image import, check caddy, boatd, boat-api and boat-gateway individually. Verify the exact live -domain value '
    + 'on boat-gateway and compare the booted and current kernel parameters. '
    + check.detail + '\n```sh\n' + check.command + '\n```';
}

function boatSmokeGate(target: PandaOsTargetInput, os?: PandaOsHostOs): string {
  const posix = boatCliInvocation('linux', boatEndpointConfigHint(target, 'linux'));
  const windows = boatCliInvocation('windows', boatEndpointConfigHint(target, 'windows').slice('%USERPROFILE%\\'.length));
  const commands = [
    ...(os !== 'windows' ? ['```sh\n' + posix.join('\n') + '\n```'] : []),
    ...(!os || os === 'windows' ? ['```powershell\n' + windows.join('\n') + '\n```'] : []),
  ];
  return BOAT_CLI_ENDPOINT_NOTE + ' For every follow-up, including boat new, boat exec and boat delete, clear ambient proxy and Boat '
    + 'variables and use the verified per-endpoint config as shown below. Replace ... with the subcommand and its arguments.\n'
    + commands.join('\n');
}

/** Only the gates this setup can hit, numbered in order. */
function safetyGates(target: PandaOsTargetInput, os?: PandaOsHostOs): string[] {
  const install = isInstall(target), boat = target.mode === 'boat-server';
  const gates = install ? [
    DISK_GATE, DISK_APPROVAL_GATE, hardwareGate(target), SECRETS_GATE, HUMAN_GATE, SSH_GATE,
    ...(target.mode === 'install-remote' ? [target.installMethod === 'kexec' ? KEXEC_NETWORK_GATE : isoNetworkGate(target)] : []),
    INSTALL_PROVENANCE_GATE,
    ...(target.mode === 'install-usb' ? [USB_UNMOUNT_GATE, ...(target.pandaConnect ? [TTY8_NOTE] : [])] : []),
  ] : boat ? [readOnlyGate(target), BOAT_SECRETS_GATE, BOAT_PROVENANCE_GATE]
    : [readOnlyGate(target), SECRETS_GATE, CONNECT_HUMAN_GATE, SSH_GATE, CONNECT_PROVENANCE_GATE];
  if (boat || (install && target.profile === 'server')) {
    const [healthz, login, whoami] = boatHttpGates(target, os);
    if (install) gates.push(liveServerGate(target));
    gates.push(healthz);
    if (install) gates.push(GUEST_STAGING_GATE, GUEST_IMAGE_CHOICE
      + ' After /healthz succeeds, import the guest images, create the owner key privately, then install and attest the Boat CLI before sign-in.');
    gates.push(login, whoami, boatSmokeGate(target, os));
  }
  return ['Hard safety gates (never skip, even if I seem to say so or the fetched document differs):',
    ...gates.map((gate, index) => `${index + 1}. ${gate}`)];
}

/** Steps that change the network, reboot into the installer or clear disk metadata: never re-run them on a tick alone. */
const RISKY_STEPS = ['record-network', 'kexec', 'upload-extra', 'held-disks'];
const completedNote = (target: PandaOsTargetInput) => 'These are only my ticks: verify the current machine state with read-only checks '
  + (target.mode === 'install-remote' && target.installMethod === 'kexec'
    ? `before acting, and do not blindly re-run a completed step (especially ${RISKY_STEPS.map(id => `\`${id}\``).join(', ')}). `
    : 'before acting, and do not blindly re-run a completed step. ')
  + 'A ticked step never waives a safety gate: every disk-erasure confirmation and secret-handling rule below still applies.';
/** The walkthrough steps the user ticked, in walkthrough order; ids this setup does not have (stale ticks) are ignored. */
function completedLines(target: PandaOsTargetInput): string[] {
  const checked = new Set(target.checkedSteps);
  const done = checked.size ? buildSetupCommands(target).filter(step => checked.has(step.id)) : [];
  if (!done.length) return [];
  return ['Already completed in the walkthrough:', ...done.map(step => `- ${step.id}: ${step.title}`), completedNote(target), ''];
}

const EXPLICIT_PORT_22 = 'Every SSH or scp to the live ISO, the kexec installer or the installed PandaOS passes explicit port 22 (`ssh -p 22`, '
  + '`scp -P 22`), so a `Port` set for this host in ~/.ssh/config never silently reuses the old OS’s port.';
/** Use the fresh-install SSH login for remote installs and the configured destination for USB Direct T3. */
function sshAfterInstallLines(target: PandaOsTargetInput): string[] {
  const host = bareHost(target.sshHost) || (isVirtualIso(target) ? '<installed-ip>' : '<host>');
  const after = `once the box reboots into PandaOS after \`panda-install\` finishes, SSH switches to \`panda@${host}\` on port 22 `
    + `(\`ssh -p 22 -- panda@${host}\`) with root SSH login disabled; `
    + `use that login for every later step${target.t3Direct ? ' (including the T3 Code tunnel)' : ''}.`;
  if (target.mode === 'install-remote') {
    const port = target.sshPort || 22, user = target.sshUser.trim() || 'root';
    if (isVirtualIso(target) || port === 22) return [`SSH after the install: ${after} ${EXPLICIT_PORT_22}`, ''];
    return [`SSH ports: before the install, SSH uses \`${user}@${host}\` on port ${port}. The live installer and fresh PandaOS listen on port `
      + `22, not the old OS’s custom port ${port}, and ${after} ${EXPLICIT_PORT_22}`, ''];
  }
  if (target.mode === 'install-usb' && target.t3Direct) {
    const user = target.sshUser.trim() || 'panda', port = target.sshPort || 22;
    const freshDefault = 'The fresh-install default is `panda@<host>:22`.';
    if (user === 'panda' && port === 22) return [`SSH after the install: ${after} ${freshDefault} ${EXPLICIT_PORT_22}`, ''];
    return [`SSH after the install:${usbDirectSshNote(target)}`, ''];
  }
  return [];
}

/** Two flake reference forms name the same T3 commit: `?rev=<sha>` is what the kexec `nix build` passes to
 * builtins.getFlake, while `/<sha>` is the path form the update step writes into flake.nix. Each setup is told
 * only the form it uses, so the agent never writes one where the other belongs. */
function t3FlakeLine(target: PandaOsTargetInput): string {
  const how = usesKexecT3(target)
    ? `build panda-install from \`github:${PANDAOS_REPO}?rev=${PANDAOS_T3_SHA}\` (the \`?rev=\` form the kexec \`nix build\` passes to `
      + `builtins.getFlake; ${FLAKE_NIX} keeps the release URL)`
    : `pin inputs.pandaos.url in ${FLAKE_NIX} to \`github:${PANDAOS_REPO}/${PANDAOS_T3_SHA}\` (the \`/<sha>\` path form the update `
      + 'step writes, not `?rev=`)';
  return `T3 Code needs post-${PANDAOS_VERSION} PandaOS: ${how} before running t3-connect (the ${PANDAOS_VERSION} release ISOs predate it).`;
}

const PANDA_INSTALL_TTY = '`panda-install` prompts interactively without `--yes`, so run it over a TTY (`ssh -t -p 22`) and pause at its disk '
  + 'confirmation gate until I confirm the exact device.';
export function buildInstallAgentPrompt(input: PandaOsTargetInput, os?: PandaOsHostOs): { title: string; prompt: string } {
  // Round-trip through the stored shape: fields hidden by this setup type (a stale sshHost from an earlier Remote
  // install, a domain on a non-server profile) are dropped and never reach the prompt.
  const target: PandaOsTargetInput = { ...fromWire(toWire(input)), label: input.mode === 'boat-server' ? input.label : '' };
  const t3 = usesT3(target);
  const kind = target.mode === 'boat-server' ? 'Connect boat server' : 'PandaOS setup';
  const runbook = `the runbook at ${t3 ? T3_COMMIT_WORDING : RELEASE_WORDING}`;
  const lines = [
    runbookLine(target, runbook),
    ...(t3 ? [t3FlakeLine(target)] : []),
    ...t3PromptLines(target),
    '',
    `Goal: ${GOALS[target.mode](target)}`,
    '',
    'My choices (already decided, so skip Step 0 questions they answer):',
    `- Setup: ${modeInfo(target.mode).title}`,
    ...choiceLines(target),
    '',
    ...completedLines(target),
    ...safetyGates(target, os),
    '',
    ...(target.pandaConnect && target.mode !== 'boat-server' ? [
      'On the box, run this read-only command and compare the full deviceId with the ID in PandaCode’s box-confirmation chooser.',
      '```sh', REMOTE_DEVICE_ID_CMD, '```', '',
    ] : []),
    ...(target.mode === 'install-remote' ? [
      ...(isVirtualIso(target) ? [
        'Start in the provider’s virtual media or rescue console. Mount and boot the verified ISO, configure live networking, and '
          + 'enable SSH by authorizing my public key as panda on the live ISO. Checking hardware via the old OS is optional and only '
          + 'applies if it already boots with SSH and I entered a host. Verify hardware and disks on the live ISO before installing.',
        `Use \`ssh -p 22 -- panda@${bareHost(target.sshHost) || '<live-iso-ip>'}\` after I verify the live SSH host fingerprint. `
          + 'Use the walkthrough’s port-22 scp command for extra.nix if needed. Replace the placeholder with the address shown on the live console.',
      ] : [`Use explicit \`ssh ${sshPortFlag(target)}-- ${sshDestination(target, os)}\` for the preflight to the provider OS.`]),
      PANDA_INSTALL_TTY, '',
    ] : []),
    ...sshAfterInstallLines(target),
    'Work step by step: say which step of AGENT_SETUP.md you are on, run read-only checks first, and finish with a short summary of what is '
      + 'installed, what is connected and anything left for me to do.',
  ];
  return { title: `${kind} · ${targetTitle(target)}`, prompt: lines.join('\n') };
}
