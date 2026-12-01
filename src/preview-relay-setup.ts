/** Browser preview for Set up this server (`remote_relay_setup_*`, src-tauri/src/remote/server_setup.rs): an in-memory
 * server, no network. previewRelay (preview-relay.ts) records each call in `__relayCalls` and routes it here. Tests steer it:
 * - `__setupPassword`: the server's password (default `PREVIEW_SETUP_PASSWORD`); another one is refused
 *   (`setup_password_wrong:`, or `sudo_password_wrong:` for the root steps).
 * - `__setupKeyWorks = true`: this computer's SSH keys already sign in, so no password is needed to add the key.
 * - `__setupKeysOnly = true`: the server never takes a password over SSH (`setup_password_refused:`).
 * - An SSH host key the preview does not trust yet (`__relayHostKey`, preview-relay.ts) stops the install first.
 * - `__setupRelay = 'unsupported' | 'missing' | 'failed' | 'already-on'` picks what `own-relay` answers; `__setupNoSudo`
 *   makes sudo refuse the user. `__setupRelayHold = true` holds the rebuild (after its first step line) until
 *   `__setupRelayRelease()`. Step lines go out as `remote://relay-setup` events, as the native side sends them.
 *   `__setupRelayWarnings = [line…]`: what `own-relay on` printed that the user must see (the reply's `warnings`).
 * - Grant (`level` control or full, anything else refused as server_setup.rs `grant_level` does), as server_setup.rs does it: the server's host has never seen this computer until something reaches it
 *   over the relay, and `grant` refuses a device it never saw (`grant_not_seen:`, after grants/admin.rs's "This host has
 *   no device …"). A grant call naming the host (`hostId`) reaches it first, which records this computer
 *   (`__setupHostSeen = true`), unless `__setupHostOffline = true` (the host does not answer over the relay). Set
 *   `__setupHostSeen = true` up front for a host that already saw this computer (it was chosen under Run on).
 * The key it installs is `PREVIEW_SETUP_PUBLIC_KEY`; `__setupInstalled` counts how often it was really added (once). */
export const PREVIEW_SETUP_COMMANDS = ['remote_relay_setup_key', 'remote_relay_setup_install', 'remote_relay_setup_relay', 'remote_relay_setup_grant'] as const;
export const PREVIEW_SETUP_PASSWORD = 'preview-inert-password';
export const PREVIEW_SETUP_PUBLIC_KEY = 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIFBhbmRhQ29kZS1rZXktZm9yLXRlc3RzLW9ubHkwMDAw pandacode-pandaos';
const FINGERPRINT = 'SHA256:pRvW0cPreviewKeyFingerprintForTestsOnly0000';
const STEPS = [
  'Step 0/3: this server\'s PandaCode has own-relay support',
  'Step 1/3: checking that this server\'s PandaCode (preview) has own-relay support',
  'Step 2/3: adding services.pandacode-host.relay = "self" to /etc/pandaos/extra.nix',
  'Step 3/3: nixos-rebuild switch --flake /etc/pandaos#pandaos (this takes a few minutes)',
];

type Emit = (name: string, payload: unknown) => void;
const w = () => window as any;
const fail = (kind: string, text: string) => Promise.reject(new Error(`${kind}: ${text}`));
const expected = () => (w().__setupPassword as string | undefined) ?? PREVIEW_SETUP_PASSWORD;

function install(args: Record<string, any>): Promise<unknown> {
  if (args.endpoint?.kind !== 'ssh' || !args.endpoint.host) return Promise.reject(new Error('Setting up the server needs its SSH host, user and port.'));
  if (w().__relayHostKey === 'unknown') return fail('host_key_unknown', 'This computer has not seen the server\'s SSH host key yet, so SSH stopped before signing in.');
  if (w().__relayHostKey === 'changed') return fail('host_key_changed', 'The server\'s SSH host key is not the one this computer saved, so SSH stopped before signing in.');
  const keyed = Boolean(w().__setupKeyWorks || w().__setupKeyAdded);
  if (!keyed) {
    if (!args.password) return fail('setup_password_needed', 'The server did not accept this computer\'s SSH keys. Enter your password once, and PandaCode adds its own key.');
    if (w().__setupKeysOnly) return fail('setup_password_refused', 'The server accepts only SSH keys, never a password (PandaOS\'s default), so PandaCode cannot add its key this way. Add the key on the server\'s console instead.');
    if (args.password !== expected()) return fail('setup_password_wrong', 'The server did not accept that password. Check it and the SSH user, then try again.');
  }
  const added = !w().__setupKeyAdded;
  if (added) { w().__setupKeyAdded = true; w().__setupInstalled = (w().__setupInstalled ?? 0) + 1; }
  return Promise.resolve({ key: added ? 'added' : 'present', signedInWith: keyed ? 'key' : 'password', publicKey: PREVIEW_SETUP_PUBLIC_KEY, fingerprint: FINGERPRINT });
}

/** The sudo check both root steps share. */
function sudo(password: unknown): Promise<void> | undefined {
  if (w().__setupNoSudo) return fail('sudo_denied', 'This SSH user may not use sudo on the server. Sign in as panda (PandaOS\'s own account), or give this user sudo rights on the server.');
  if (!password) return fail('sudo_password_needed', 'sudo on the server needs your password. Enter it, then try again.');
  if (password !== expected()) return fail('sudo_password_wrong', 'sudo did not accept the password. Check it (it is your password on the server), then try again.');
  return undefined;
}

async function relay(args: Record<string, any>, emit: Emit): Promise<unknown> {
  const mode = w().__setupRelay as string | undefined;
  if (mode === 'missing') return fail('own_relay_missing', 'This server\'s PandaOS has no own relay yet (panda-connect has no own-relay command). Point it at a PandaOS revision with relay support first.');
  if (mode === 'unsupported') return fail('own_relay_unsupported', 'The server\'s PandaCode needs a newer build for its own relay. This server\'s PandaCode (preview) lacks own-relay support: own-relay on needs a newer (custom) PandaCode build first');
  emit('remote://relay-setup', { line: STEPS[0] });
  const refused = sudo(args.sudoPassword);
  if (refused) return refused;
  const warnings = Array.isArray(w().__setupRelayWarnings) ? w().__setupRelayWarnings as string[] : [];
  if (mode === 'already-on' || w().__setupRelayOn) return { relay: 'already-on', warnings };
  emit('remote://relay-setup', { line: STEPS[1] });
  if (w().__setupRelayHold) await new Promise<void>(resolve => { w().__setupRelayRelease = resolve; });
  if (mode === 'failed') return fail('own_relay_failed', 'Turning on the server\'s own relay failed. panda-connect: the rebuild failed and nothing was switched; /etc/pandaos/extra.nix is as it was before.');
  emit('remote://relay-setup', { line: STEPS[2] });
  emit('remote://relay-setup', { line: STEPS[3] });
  w().__setupRelayOn = true;
  return { relay: 'on', warnings };
}

function grant(args: Record<string, any>): Promise<unknown> {
  const level = args.level ?? 'control';
  if (level !== 'control' && level !== 'full') return Promise.reject(new Error('PandaCode can grant Control or Full only.'));
  // server_setup.rs `introduce`: one `host.hello` over the relay before the SSH grant, so the host records this computer.
  if (typeof args.hostId === 'string' && args.hostId && !w().__setupHostOffline) w().__setupHostSeen = true;
  const refused = sudo(args.sudoPassword);
  if (refused) return refused;
  if (!w().__setupHostSeen) return fail('grant_not_seen', 'The server\'s PandaCode host has not seen this computer yet, and it can grant only a computer that has reached it over the relay. PandaCode could not reach it just now.');
  w().__setupGranted = args.deviceId;
  w().__setupGrantedLevel = level;
  return Promise.resolve({ granted: level });
}

export function previewRelaySetup(command: string, args: Record<string, any>, emit: Emit): Promise<unknown> {
  switch (command) {
    case 'remote_relay_setup_key': return Promise.resolve({ publicKey: PREVIEW_SETUP_PUBLIC_KEY, fingerprint: FINGERPRINT });
    case 'remote_relay_setup_install': return install(args);
    case 'remote_relay_setup_relay': return relay(args, emit);
    case 'remote_relay_setup_grant': return grant(args);
    default: return Promise.reject(new Error(`Unknown preview command: ${command}`));
  }
}
